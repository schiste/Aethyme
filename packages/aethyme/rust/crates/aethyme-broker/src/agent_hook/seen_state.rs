//! The once-per-change memory of what an agent was told.

use super::*;

/// The once-per-change memory of what this session's agent was already
/// told. A small file in the main checkout's Git directory: never tracked,
/// never shared, and a PreToolUse hook (read-only on the broker) can write
/// it. Losing it only repeats a note.
pub(crate) struct SeenState {
    path: Option<std::path::PathBuf>,
    keys: Vec<String>,
    dirty: bool,
}

/// Remembered notes per session; the oldest are forgotten first.
const SEEN_CAPACITY: usize = 256;

impl SeenState {
    pub(crate) fn load(main_root: &std::path::Path, session_id: i64) -> Self {
        let path = hook_state_path(main_root, "hook-seen", session_id);
        let keys = path
            .as_deref()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            keys,
            dirty: false,
        }
    }

    pub(super) fn contains(&self, key: &str) -> bool {
        self.keys.iter().any(|seen| seen == key)
    }

    pub(crate) fn first_time(&mut self, key: &str) -> bool {
        if self.contains(key) {
            return false;
        }
        self.keys.push(key.to_string());
        if self.keys.len() > SEEN_CAPACITY {
            let excess = self.keys.len() - SEEN_CAPACITY;
            self.keys.drain(..excess);
        }
        self.dirty = true;
        true
    }

    pub(crate) fn save(&self) {
        if self.dirty {
            save_hook_state(self.path.as_deref(), &self.keys);
        }
    }
}
