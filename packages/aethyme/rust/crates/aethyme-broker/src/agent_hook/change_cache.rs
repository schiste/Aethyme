//! Remembered "is this file changed" answers.

use super::*;

/// Remembered "is this file changed in that session" answers, keyed so a
/// stale answer cannot be read back (see [`resolve_current_changes`]). Kept
/// beside [`SeenState`] and, like it, losing the file only costs a Git call.
pub(super) struct ChangeCache {
    path: Option<std::path::PathBuf>,
    entries: Vec<(String, bool)>,
    dirty: bool,
}

/// Remembered answers per session; the oldest are forgotten first. Larger
/// than [`SEEN_CAPACITY`] because most answers are "not changed", one per
/// live session per file edited.
const CHANGE_CACHE_CAPACITY: usize = 2048;

impl ChangeCache {
    pub(super) fn load(main_root: &std::path::Path, session_id: i64) -> Self {
        let path = hook_state_path(main_root, "hook-changes", session_id);
        let entries = path
            .as_deref()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            entries,
            dirty: false,
        }
    }

    pub(super) fn get(&self, key: &str) -> Option<bool> {
        self.entries
            .iter()
            .rev()
            .find(|(seen, _)| seen == key)
            .map(|(_, changed)| *changed)
    }

    pub(super) fn insert(&mut self, key: String, changed: bool) {
        self.entries.retain(|(seen, _)| *seen != key);
        self.entries.push((key, changed));
        if self.entries.len() > CHANGE_CACHE_CAPACITY {
            let excess = self.entries.len() - CHANGE_CACHE_CAPACITY;
            self.entries.drain(..excess);
        }
        self.dirty = true;
    }

    pub(super) fn save(&self) {
        if self.dirty {
            save_hook_state(self.path.as_deref(), &self.entries);
        }
    }
}
