//! What restoring a retired checkout reports.

use super::*;

/// What a restore for reuse put back, for the command's output.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct CheckoutRestored {
    pub path: PathBuf,
    pub archive: PathBuf,
    pub branch: String,
    /// The archived HEAD the checkout is at.
    pub head: String,
    pub branch_recreated: bool,
    pub bundle_used: bool,
    /// Set when the branch was not at the archived HEAD: the checkout is
    /// detached there.
    pub detached: Option<DetachedRestore>,
    /// The one command that rebuilds the dependencies a restore never
    /// brings back, when the repository declares its preparation.
    pub next_action: Option<String>,
    /// Set when the checkout came back from its snapshot, not an archive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<SnapshotRestore>,
}

/// How restoring a checkout from its snapshot ended.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct SnapshotRestore {
    /// `restored`, `base_moved`, `snapshot_restore_conflicted`,
    /// `snapshot_restore_verify_failed` or `snapshot_restore_failed`.
    pub status: &'static str,
    /// The checkout was not at the snapshot's HEAD: the state was applied on
    /// the branch's new tip.
    pub base_moved: bool,
    /// The snapshot's HEAD is not on the session branch: the checkout is at
    /// H, on a `<branch>-restored` branch or detached, not on the branch tip.
    pub off_branch: bool,
    /// Paths the apply could not merge.
    pub conflicted: Vec<String>,
    /// What to do when the edits did not come back whole.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_action: Option<String>,
    /// The branch this restore itself created (the session branch it
    /// recreated, or `<branch>-restored`); a failed restore deletes it again.
    /// Never a branch that was there before.
    #[serde(skip)]
    pub created_branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct DetachedRestore {
    pub branch_tip: String,
    pub archived_head: String,
    /// Keeps the restored state on a new branch; compare it with the branch
    /// before choosing.
    pub reconcile_command: String,
    pub compare_command: String,
}

impl CheckoutRestored {
    pub(super) fn new(
        path: &Path,
        archive: &Path,
        branch: &str,
        restored: &crate::cleanup_resolve::ArchiveRestore,
    ) -> Self {
        let quoted = format!("'{}'", path.display().to_string().replace('\'', "'\\''"));
        Self {
            path: path.to_path_buf(),
            archive: archive.to_path_buf(),
            branch: branch.to_string(),
            head: restored.head.clone(),
            branch_recreated: restored.branch_recreated,
            bundle_used: restored.bundle_used,
            detached: restored
                .detached_branch_tip
                .as_ref()
                .map(|tip| DetachedRestore {
                    branch_tip: tip.clone(),
                    archived_head: restored.head.clone(),
                    reconcile_command: format!("git -C {quoted} switch -c '{branch}-restored'"),
                    compare_command: format!(
                        "git -C {quoted} log --oneline --left-right {}...{tip}",
                        restored.head
                    ),
                }),
            next_action: None,
            snapshot: None,
        }
    }

    pub(super) fn new_from_snapshot(
        path: &Path,
        snapshot_ref: &str,
        branch: &str,
        branch_recreated: bool,
        snapshot: SnapshotRestore,
    ) -> Self {
        Self {
            path: path.to_path_buf(),
            archive: PathBuf::from(snapshot_ref),
            branch: branch.to_string(),
            head: String::new(),
            branch_recreated,
            bundle_used: false,
            detached: None,
            next_action: None,
            snapshot: Some(snapshot),
        }
    }

    /// The lines printed after a restore; the detached case first and loud.
    pub(crate) fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(detached) = &self.detached {
            lines.push(format!(
                "WARNING: branch {} moved since the checkout was archived (tip {}); the restored \
                 checkout is DETACHED at the archived HEAD {}.",
                self.branch, detached.branch_tip, detached.archived_head
            ));
            lines.push(format!("  compare:   {}", detached.compare_command));
            lines.push(format!("  reconcile: {}", detached.reconcile_command));
        }
        if let Some(snapshot) = &self.snapshot {
            if snapshot.off_branch {
                lines.push(format!(
                    "WARNING: the saved commits are not on branch {}; the checkout is at the saved HEAD, not the branch tip.",
                    self.branch
                ));
            }
            match snapshot.status {
                "restored" => {}
                "base_moved" => lines.push(format!(
                    "WARNING: branch {} moved since the checkout was removed; its saved edits were applied on the new tip and could not be verified.",
                    self.branch
                )),
                status => lines.push(format!(
                    "WARNING: {status}: the saved edits did not apply cleanly{}; the snapshot ref {} is kept.",
                    if snapshot.conflicted.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", snapshot.conflicted.join(", "))
                    },
                    self.archive.display()
                )),
            }
            if let Some(next) = &snapshot.next_action {
                lines.push(format!("  next: {next}"));
            }
        }
        lines.push(format!(
            "Restored the checkout at {} from {}{}.",
            self.path.display(),
            self.archive.display(),
            if self.branch_recreated {
                format!(" (branch {} recreated)", self.branch)
            } else {
                String::new()
            }
        ));
        if let Some(next) = &self.next_action {
            lines.push(format!(
                "Dependencies are not restored; prepare the session again before building or testing: {next}"
            ));
        }
        lines
    }
}
