// Copyright 2026 the CodeLibs Project and the Others.
// SPDX-License-Identifier: Apache-2.0

//! Receives change notifications from the operating system.

use std::path::PathBuf;
use std::sync::mpsc::Sender;

use chrono::{DateTime, FixedOffset, Local};
use notify::event::{ModifyKind, RemoveKind, RenameMode};
use notify::{
    Config, ErrorKind, Event, EventKind, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher,
};

use crate::Result;
use crate::change::{Kind, Notice};
use crate::config::WatchConfig;

/// What the processing loop receives.
#[derive(Debug)]
pub enum Msg {
    Notice {
        watch: usize,
        path: PathBuf,
        notice: Notice,
        at: DateTime<FixedOffset>,
    },
    Overflow {
        watch: usize,
    },
    Error {
        watch: usize,
        message: String,
    },
    Stop,
}

/// What a notification means for its path, or `None` if it produces no row.
pub fn notice(kind: &EventKind) -> Option<Notice> {
    match kind {
        EventKind::Create(_) => Some(Notice::Appeared),
        EventKind::Modify(ModifyKind::Name(mode)) => match mode {
            RenameMode::From => Some(Notice::Gone(Kind::Unknown)),
            RenameMode::To => Some(Notice::Appeared),
            // Repeats the From and To notifications.
            RenameMode::Both => None,
            _ => Some(Notice::Modified),
        },
        EventKind::Modify(_) => Some(Notice::Modified),
        EventKind::Remove(RemoveKind::File) => Some(Notice::Gone(Kind::File)),
        EventKind::Remove(RemoveKind::Folder) => Some(Notice::Gone(Kind::Dir)),
        EventKind::Remove(RemoveKind::Any) => Some(Notice::Gone(Kind::Unknown)),
        EventKind::Remove(RemoveKind::Other)
        | EventKind::Access(_)
        | EventKind::Any
        | EventKind::Other => None,
    }
}

/// Starts watching one directory. Notifications are only queued.
pub fn start(index: usize, watch: &WatchConfig, tx: Sender<Msg>) -> Result<RecommendedWatcher> {
    let handler = move |result: notify::Result<Event>| {
        let at = Local::now().fixed_offset();
        // A send fails only while the agent is stopping.
        let send = |msg| {
            let _ = tx.send(msg);
        };
        let event = match result {
            Ok(event) => event,
            Err(e) => {
                send(Msg::Error {
                    watch: index,
                    message: describe(&e),
                });
                return;
            }
        };
        if event.need_rescan() {
            send(Msg::Overflow { watch: index });
        }
        if event.kind == EventKind::Remove(RemoveKind::Other) {
            for path in &event.paths {
                send(Msg::Error {
                    watch: index,
                    message: format!("no longer watched (unmounted?): {}", path.display()),
                });
            }
        }
        if let Some(notice) = notice(&event.kind) {
            for path in event.paths {
                send(Msg::Notice {
                    watch: index,
                    path,
                    notice,
                    at,
                });
            }
        }
    };
    // Access events are not wanted, and links are not followed.
    let config = Config::default()
        .with_event_kinds(EventKindMask::CORE)
        .with_follow_symlinks(false);
    let mode = if watch.recursive {
        RecursiveMode::Recursive
    } else {
        RecursiveMode::NonRecursive
    };
    let mut watcher = RecommendedWatcher::new(handler, config)?;
    watcher
        .watch(&watch.path, mode)
        .map_err(|e| format!("cannot watch {}: {}", watch.path.display(), describe(&e)))?;
    Ok(watcher)
}

fn describe(error: &notify::Error) -> String {
    match error.kind {
        ErrorKind::MaxFilesWatch => format!("{error}: raise fs.inotify.max_user_watches"),
        _ => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use notify::event::{AccessKind, CreateKind, DataChange, MetadataKind};

    use super::*;

    #[test]
    fn notices() {
        let cases = [
            (EventKind::Create(CreateKind::Any), Some(Notice::Appeared)),
            (
                EventKind::Create(CreateKind::Folder),
                Some(Notice::Appeared),
            ),
            (
                EventKind::Modify(ModifyKind::Name(RenameMode::To)),
                Some(Notice::Appeared),
            ),
            (
                EventKind::Remove(RemoveKind::File),
                Some(Notice::Gone(Kind::File)),
            ),
            (
                EventKind::Remove(RemoveKind::Folder),
                Some(Notice::Gone(Kind::Dir)),
            ),
            (
                EventKind::Remove(RemoveKind::Any),
                Some(Notice::Gone(Kind::Unknown)),
            ),
            (
                EventKind::Modify(ModifyKind::Name(RenameMode::From)),
                Some(Notice::Gone(Kind::Unknown)),
            ),
            (
                EventKind::Modify(ModifyKind::Data(DataChange::Any)),
                Some(Notice::Modified),
            ),
            (
                EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any)),
                Some(Notice::Modified),
            ),
            (EventKind::Modify(ModifyKind::Any), Some(Notice::Modified)),
            // An unmounted file system is not a removal of its files.
            (EventKind::Remove(RemoveKind::Other), None),
            (EventKind::Modify(ModifyKind::Name(RenameMode::Both)), None),
            (EventKind::Access(AccessKind::Any), None),
            (EventKind::Any, None),
            (EventKind::Other, None),
        ];
        for (kind, expected) in cases {
            assert_eq!(notice(&kind), expected, "{kind:?}");
        }
    }
}
