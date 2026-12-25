//! Removing a leftover worktree root.

use super::*;

impl Step<'_> {
    /// Judge and remove one candidate leftover worktree root.
    pub(super) fn handle_leftover_root(&mut self, path: &Path, registered_live: bool) {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_string();
        let facts = |scan: Option<MarkerScan>| LeftoverFacts {
            registered_live,
            quick_test: super::super::is_quick_test_pool(&name),
            marker_repository_exists: marker_repository_exists(path),
            scan,
        };
        let scan = scan_markers(path);
        let Some(first) = scan else {
            return;
        };
        if !first.evidence && !super::super::is_quick_test_pool(&name) {
            // Not one of Aethyme's: not even counted.
            return;
        }
        self.outcome(LEFTOVER_WORKTREE_ROOT).found += 1;
        let age = self.now_ms.saturating_sub(first.newest_ms);
        match judge_leftover_root(facts(scan), self.now_ms, self.max_age) {
            Ok(()) => {}
            Err("recent") => {
                let outcome = self.outcome(LEFTOVER_WORKTREE_ROOT);
                outcome.kept_in_use += 1;
                outcome.kept_aged(age);
                return;
            }
            Err(_) => {
                crate::phase_telemetry::add(
                    "storage_artifact_age_leftover_worktree_root_kept_unproven",
                    Duration::ZERO,
                );
                self.outcome(LEFTOVER_WORKTREE_ROOT).kept_unproven += 1;
                return;
            }
        }
        // Scanned again right before the deletion.
        if judge_leftover_root(
            facts(scan_markers(path)),
            super::super::now_ms(),
            self.max_age,
        )
        .is_err()
        {
            self.outcome(LEFTOVER_WORKTREE_ROOT).kept_unproven += 1;
            return;
        }
        let (done, bytes) = self.delete(path);
        if done {
            crate::phase_telemetry::add(
                "storage_artifact_age_leftover_worktree_root_removed",
                Duration::ZERO,
            );
            let outcome = self.outcome(LEFTOVER_WORKTREE_ROOT);
            outcome.removed_for_age += 1;
            outcome.removed_for_age_bytes = outcome.removed_for_age_bytes.saturating_add(bytes);
        }
        self.pause();
    }
}

/// Whether the repository the worktree-root marker in `root` names exists;
/// `None` without a marker. A marker that cannot be read or names nothing
/// counts as naming one that exists (the root is kept).
fn marker_repository_exists(root: &Path) -> Option<bool> {
    let marker = root.join(crate::broker::WORKTREE_ROOT_MARKER);
    match fs::symlink_metadata(&marker) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => return Some(true),
        Ok(_) => {}
    }
    let repository = fs::read(&marker)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|value| {
            value
                .get("repository_root")
                .and_then(serde_json::Value::as_str)
                .map(PathBuf::from)
        });
    Some(repository.is_none_or(|repository| repository.exists()))
}
