// Copyright 2026 the CodeLibs Project and the Others.
// SPDX-License-Identifier: Apache-2.0

//! The processing loop of the resident agent.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::Instant;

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
    ctx: WatchCtx,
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
        if path == self.ctx.root {
            if matches!(notice, Notice::Gone(_)) {
                log::error!("the watched directory was removed or renamed: {path}");
                self.watcher = None;
            }
            return;
        }
        self.pending.add(path, notice, at);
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
    let mut watches = Vec::with_capacity(config.watches.len());
    for (index, watch) in config.watches.iter().enumerate() {
        if !watch.path.is_dir() {
            return Err(format!("not a directory: {}", watch.path.display()).into());
        }
        watches.push(Watch {
            ctx: WatchCtx::new(config, watch)?,
            pending: Pending::default(),
            watcher: Some(watch::start(index, watch, tx.clone())?),
        });
    }
    ready();

    let mut output = Output::new(Writer::new(config), config.max_rows, RETRY, stop);
    // When the pending paths must be written.
    let mut deadline: Option<Instant> = None;
    loop {
        // Checked here too: a steady stream of messages never lets recv_timeout expire.
        if deadline.is_some_and(|d| Instant::now() >= d) {
            flush(&mut watches, &mut output);
            deadline = None;
        }
        let msg = match deadline {
            None => rx.recv().ok(),
            Some(d) => match rx.recv_timeout(d.saturating_duration_since(Instant::now())) {
                Ok(msg) => Some(msg),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => None,
            },
        };
        match msg {
            None | Some(Msg::Stop) => break,
            Some(Msg::Notice {
                watch,
                path,
                notice,
                at,
            }) => {
                watches[watch].add(&path, notice, at);
                let pending: usize = watches.iter().map(|w| w.pending.len()).sum();
                if pending >= config.max_rows {
                    flush(&mut watches, &mut output);
                    deadline = None;
                } else if pending > 0 && deadline.is_none() {
                    deadline = Some(Instant::now() + config.flush_interval);
                }
            }
            Some(Msg::Overflow { watch }) => log::warn!(
                "notifications were lost, some changes are missing: {}",
                watches[watch].ctx.root
            ),
            Some(Msg::Error { watch, message }) => {
                log::error!("{}: {message}", watches[watch].ctx.root)
            }
        }
    }
    flush(&mut watches, &mut output);
    Ok(())
}

/// Writes one output unit: all deletes first, then files, then directory contents.
fn flush(watches: &mut [Watch], output: &mut Output) {
    let mut units = Vec::with_capacity(watches.len());
    for watch in watches.iter_mut() {
        let root = &watch.ctx.root;
        let pending = std::mem::take(&mut watch.pending);
        units.push(resolve(pending, &watch.ctx, &|path| real_state(root, path)));
    }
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
    for (watch, (roots, listed)) in watches.iter().zip(walks) {
        // Never cancelled: the deletes are written, so stopping here would lose files.
        walk(roots, &watch.ctx, &listed, &|| false, &mut |record| {
            output.push(record)
        });
    }
    output.flush();
}
