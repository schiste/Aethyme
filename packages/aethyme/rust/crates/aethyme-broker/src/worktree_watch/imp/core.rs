//! What the watcher holds, and adding and forgetting worktrees.

use super::*;

pub(super) struct Watched {
    pub(super) path: PathBuf,
    pub(super) placement: Placement,
    /// The counter on disk in `seen/<key>`, once one was written.
    pub(super) published: Option<u64>,
    /// A change arrived since the watcher last decided about this worktree.
    pub(super) changed: bool,
}

/// Everything the watcher decides, without the file-system watcher, so
/// tests can drive each ordering of changes, claims and answers.
pub(crate) struct Core {
    pub(super) epoch: String,
    /// The last counter handed out. Shared by every worktree, so a
    /// counter is never published twice in one epoch, not even for a
    /// worktree that was forgotten and requested again.
    pub(super) sequence: u64,
    pub(super) watching: HashMap<String, Watched>,
    pub(crate) stats: Arc<Stats>,
}

impl Core {
    pub(crate) fn new(epoch: String, stats: Arc<Stats>) -> Self {
        Self {
            epoch,
            sequence: 0,
            watching: HashMap::new(),
            stats,
        }
    }

    pub(crate) fn watch(&mut self, key: String, path: PathBuf, placement: Placement) {
        self.watching.insert(
            key,
            Watched {
                path,
                placement,
                published: None,
                changed: false,
            },
        );
        self.stats
            .watched
            .store(self.watching.len() as u64, Ordering::Relaxed);
    }

    pub(super) fn forget(&mut self, key: &str) -> Option<(PathBuf, Placement)> {
        let removed = self
            .watching
            .remove(key)
            .map(|watched| (watched.path, watched.placement));
        self.stats
            .watched
            .store(self.watching.len() as u64, Ordering::Relaxed);
        removed
    }
}
