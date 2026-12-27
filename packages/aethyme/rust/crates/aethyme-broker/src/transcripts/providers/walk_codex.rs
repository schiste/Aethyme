//! Walking the Codex transcript directories.

use super::*;

impl Walker<'_> {
    /// Codex's live tree: `sessions/YYYY/MM/DD/rollout-*.jsonl`.
    pub(super) fn codex_sessions(&mut self, directory: &Path, archived_root: &Path, depth: usize) {
        let Some(entries) = self.entries(directory, |name, is_dir| {
            (is_dir && depth < 3)
                || name.starts_with("rollout-") && name.ends_with(".jsonl")
                || name.starts_with(TEMP_PREFIX)
        }) else {
            return;
        };
        for (path, metadata) in entries {
            if metadata.is_dir() && depth < 3 {
                self.codex_sessions(&path, archived_root, depth + 1);
            } else if metadata.is_file() && !self.note_temp(&path, &metadata) {
                let rollout = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("rollout-") && name.ends_with(".jsonl"));
                if rollout && let Some(destination) = codex_destination(archived_root, &path) {
                    self.push(Provider::Codex, path, &metadata, destination);
                }
            }
        }
    }

    /// Transcripts Codex already archived but left uncompressed.
    pub(super) fn codex_archived(&mut self, archived_root: &Path) {
        let Some(entries) = self.entries(archived_root, |name, _| {
            name.starts_with("rollout-") && name.ends_with(".jsonl")
                || name.starts_with(TEMP_PREFIX)
        }) else {
            return;
        };
        for (path, metadata) in entries {
            if !metadata.is_file() || self.note_temp(&path, &metadata) {
                continue;
            }
            let rollout = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("rollout-") && name.ends_with(".jsonl"));
            if rollout && let Some(destination) = codex_destination(archived_root, &path) {
                self.push(Provider::Codex, path, &metadata, destination);
            }
        }
    }
}
