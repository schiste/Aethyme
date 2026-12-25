//! Walking one entry under a time budget.

use super::*;

/// The worker's heartbeat, called at most every [`super::BEAT_EVERY`]; once
/// it reports the lock lost, every walk stops.
pub(super) struct Beat<'a> {
    pub(super) beat: &'a mut dyn FnMut() -> bool,
    pub(super) last: Option<Instant>,
    pub(super) lost: bool,
}

impl Beat<'_> {
    /// False once the worker lock is lost.
    pub(super) fn tick(&mut self) -> bool {
        if !self.lost
            && self
                .last
                .is_none_or(|last| last.elapsed() >= super::super::BEAT_EVERY)
        {
            self.last = Some(Instant::now());
            self.lost = !(self.beat)();
        }
        !self.lost
    }
}

/// What one entry's walk found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct EntryWalk {
    pub(super) bytes: u64,
    pub(super) complete: bool,
}

/// One top-level entry, as the listing saw it.
pub(super) struct Listed {
    pub(super) key: String,
    pub(super) path: PathBuf,
    pub(super) bytes: u64,
    pub(super) is_dir: bool,
    pub(super) same_device: bool,
}

/// Walk one directory entry until `deadline`. Directories are read lazily,
/// one open listing at a time; the deadline and the heartbeat are checked
/// every [`CHECK_EVERY`] children; at most [`PENDING_LIMIT`] directories
/// wait in the queue, and past it the entry is measured only in part rather
/// than holding more paths. Never follows a link nor leaves `device`.
pub(super) fn walk_entry(
    path: &Path,
    bytes: u64,
    device: u64,
    deadline: Instant,
    beat: &mut Beat<'_>,
) -> EntryWalk {
    use std::os::unix::fs::MetadataExt as _;
    let mut walk = EntryWalk {
        bytes,
        complete: true,
    };
    let mut pending = vec![path.to_path_buf()];
    let mut children = 0usize;
    while let Some(directory) = pending.pop() {
        if Instant::now() >= deadline || !beat.tick() {
            walk.complete = false;
            return walk;
        }
        let Ok(listing) = fs::read_dir(&directory) else {
            continue;
        };
        for child in listing {
            children += 1;
            if children.is_multiple_of(CHECK_EVERY) && (Instant::now() >= deadline || !beat.tick())
            {
                walk.complete = false;
                return walk;
            }
            let Ok(child) = child else {
                continue;
            };
            // `DirEntry::metadata` does not follow a symbolic link.
            let Ok(metadata) = child.metadata() else {
                continue;
            };
            if metadata.dev() != device {
                continue;
            }
            walk.bytes = walk
                .bytes
                .saturating_add(super::super::allocated(&metadata));
            if metadata.is_dir() {
                if pending.len() < PENDING_LIMIT {
                    pending.push(child.path());
                } else {
                    walk.complete = false;
                }
            }
        }
    }
    walk
}
