// Copyright 2026 the CodeLibs Project and the Others.
// SPDX-License-Identifier: Apache-2.0

//! The processing loop of the resident agent.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use notify::RecommendedWatcher;

use crate::Result;
use crate::change::{Notice, Pending, WatchCtx, real_state, resolve};
use crate::config::Config;
use crate::paths::slash;
use crate::walk::walk;
use crate::watch::{self, Msg};
use crate::writer::{Output, RETRY, Writer};

/// One watched directory and what was reported about it since the last output.
struct Watch {
    /// The watched directory, with `/` as separator.
    root: String,
    pending: Pending,
    /// `None` once the watched directory is gone.
    watcher: Option<RecommendedWatcher>,
}

impl Watch {
    fn add(&mut self, path: &Path, notice: Notice, at: chrono::DateTime<chrono::FixedOffset>) {
        if self.watcher.is_none() {
            return;
        }
        let Some(path) = slash(path) else {
            log::warn!("skipped a name that is not UTF-8: {path:?}");
            return;
        };
        if path == self.root {
            if matches!(notice, Notice::Gone(_)) {
                log::error!("the watched directory was removed or renamed: {path:?}");
                self.watcher = None;
            }
            return;
        }
        self.pending.add(path, notice, at);
    }
}

/// Where the messages arrive. They are also taken while the output directory cannot be
/// written, so that repeated notifications are merged instead of queued.
struct Inbox {
    rx: Receiver<Msg>,
    watches: Vec<Watch>,
    stop: Arc<AtomicBool>,
    stopped: bool,
}

impl Inbox {
    /// Accepts one message, waiting until `until` at the latest.
    fn receive(&mut self, until: Option<Instant>) {
        let msg = match until {
            None => self.rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(until) => self
                .rx
                .recv_timeout(until.saturating_duration_since(Instant::now())),
        };
        match msg {
            Ok(Msg::Notice {
                watch,
                path,
                notice,
                at,
            }) => self.watches[watch].add(&path, notice, at),
            Ok(Msg::Overflow { watch }) => log::warn!(
                "notifications were lost, some changes are missing: {:?}",
                self.watches[watch].root
            ),
            Ok(Msg::Error { watch, message }) => {
                log::error!("{:?}: {message}", self.watches[watch].root)
            }
            Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => {
                self.stopped = true;
                // The output gives up instead of retrying for ever.
                self.stop.store(true, Ordering::SeqCst);
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }

    /// Accepts messages for `time`, or until a stop.
    fn receive_for(&mut self, time: Duration) {
        let until = Instant::now() + time;
        while !self.stopped && Instant::now() < until {
            self.receive(Some(until));
        }
    }

    fn pending(&self) -> usize {
        self.watches.iter().map(|w| w.pending.len()).sum()
    }
}

/// Watches the configured directories until `Msg::Stop` arrives, then writes what is
/// left. `ready` is called once all directories are watched.
pub fn run(
    config: &Config,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    stop: Arc<AtomicBool>,
    ready: impl FnOnce(),
) -> Result<()> {
    let mut contexts = Vec::with_capacity(config.watches.len());
    let mut watches = Vec::with_capacity(config.watches.len());
    for (index, watch) in config.watches.iter().enumerate() {
        if !watch.path.is_dir() {
            return Err(format!("not a directory: {}", watch.path.display()).into());
        }
        let context = WatchCtx::new(config, watch)?;
        watches.push(Watch {
            root: context.root.clone(),
            pending: Pending::default(),
            watcher: Some(watch::start(index, watch, tx.clone())?),
        });
        contexts.push(context);
    }
    ready();

    let inbox = RefCell::new(Inbox {
        rx,
        watches,
        stop: stop.clone(),
        stopped: false,
    });
    let mut output = Output::new(Writer::new(config), config.max_rows, RETRY, stop)
        .idle(|time| inbox.borrow_mut().receive_for(time));
    // When the pending paths must be written.
    let mut deadline: Option<Instant> = None;
    while !inbox.borrow().stopped {
        let pending = inbox.borrow().pending();
        // Checked before receiving: a steady stream of messages never lets a wait expire,
        // and messages may have arrived during the last output.
        let due = pending >= config.max_rows || deadline.is_some_and(|d| Instant::now() >= d);
        if pending > 0 && due {
            flush(&contexts, &inbox, &mut output);
            deadline = None;
            continue;
        }
        if pending > 0 && deadline.is_none() {
            deadline = Some(Instant::now() + config.flush_interval);
        }
        inbox.borrow_mut().receive(deadline);
    }
    flush(&contexts, &inbox, &mut output);
    Ok(())
}

/// Writes one output unit: all deletes first, then files, then directory contents.
fn flush(contexts: &[WatchCtx], inbox: &RefCell<Inbox>, output: &mut Output) {
    // The inbox is borrowed only here: it takes messages while the output retries.
    let taken: Vec<Pending> = inbox
        .borrow_mut()
        .watches
        .iter_mut()
        .map(|w| std::mem::take(&mut w.pending))
        .collect();
    let mut units: Vec<_> = contexts
        .iter()
        .zip(taken)
        .map(|(context, pending)| {
            resolve(pending, context, &|path| real_state(&context.root, path))
        })
        .collect();
    for unit in &mut units {
        for record in unit.deletes.drain(..) {
            output.push(record);
        }
    }
    let mut walks = Vec::with_capacity(units.len());
    for unit in units {
        let listed: HashSet<String> = unit.upserts.iter().map(|r| r.path.clone()).collect();
        for record in unit.upserts {
            output.push(record);
        }
        walks.push((unit.walks, listed));
    }
    for (context, (roots, listed)) in contexts.iter().zip(walks) {
        // Never cancelled: the deletes are written, so stopping here would lose files.
        walk(roots, context, &listed, &|| false, &mut |record| {
            output.push(record)
        });
    }
    output.flush();
}
