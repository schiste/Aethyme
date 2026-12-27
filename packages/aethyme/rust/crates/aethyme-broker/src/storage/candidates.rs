//! The removal candidates of one root.

use super::*;

#[derive(Debug, Default)]
pub(super) struct EntryBuilder {
    pub(super) on_disk: bool,
    pub(super) git_registered: bool,
    pub(super) ledger_claimed: bool,
    pub(super) git_marker: bool,
    pub(super) session_ids: Vec<i64>,
    pub(super) estimated_bytes: Option<u64>,
    pub(super) estimated_inodes: Option<u64>,
}

impl EntryBuilder {
    pub(super) fn finish(self, path: PathBuf) -> StorageEntry {
        let mut missing_from = Vec::new();
        if !self.on_disk {
            missing_from.push(StorageSource::Disk);
        }
        if !self.git_registered {
            missing_from.push(StorageSource::GitRegistration);
        }
        if !self.ledger_claimed {
            missing_from.push(StorageSource::SessionLedger);
        }
        let kind = self.on_disk.then_some(if self.git_marker {
            StorageDirectoryKind::Worktree
        } else {
            StorageDirectoryKind::StrayDirectory
        });
        StorageEntry {
            path,
            on_disk: self.on_disk,
            git_registered: self.git_registered,
            ledger_claimed: self.ledger_claimed,
            missing_from,
            kind,
            git_marker: self.git_marker,
            session_ids: self.session_ids,
            estimated_bytes: self.estimated_bytes,
            estimated_inodes: self.estimated_inodes,
        }
    }
}

pub(super) fn candidates_for_root(
    root: &StorageRoot,
    orphan_worktree_roots_days: u32,
) -> Vec<StorageCandidate> {
    if root.filesystem_kind != StorageFilesystemKind::Directory
        || root.marker_status != StorageMarkerStatus::Valid
        || !root.blockers.is_empty()
    {
        return Vec::new();
    }
    let Some(repository_key) = root.repository_key.clone() else {
        return Vec::new();
    };
    let Some(repository_root) = root.repository_root.clone() else {
        return Vec::new();
    };
    let Some(marker_sha256) = root.marker_sha256.clone() else {
        return Vec::new();
    };
    if root.owner_exists == Some(false) {
        if root
            .age_days
            .is_some_and(|age| age >= orphan_worktree_roots_days)
        {
            return vec![StorageCandidate {
                kind: StorageCandidateKind::OrphanRoot,
                path: root.path.clone(),
                root_path: root.path.clone(),
                repository_key,
                repository_root,
                git_marker: false,
                estimated_bytes: root.estimated_bytes,
                estimated_inodes: root.estimated_inodes,
                reason: "owning repository no longer exists".into(),
                marker_sha256,
            }];
        }
        return Vec::new();
    }
    if root.owner_exists != Some(true) || !root.blockers.is_empty() {
        return Vec::new();
    }
    // Nothing but bookkeeping, and no session holds or keeps a worktree here:
    // the repository's last worktree is gone, and only a host-level sweep ever
    // looks at the root again. The grace period is the orphan one, which keeps
    // a root out of review while a `broker start` may still be filling it; the
    // next start rewrites the marker and build defaults if the root is gone.
    if root.empty && root.reconciliation.entries.is_empty() {
        if root
            .age_days
            .is_some_and(|age| age >= orphan_worktree_roots_days)
        {
            return vec![StorageCandidate {
                kind: StorageCandidateKind::EmptyRoot,
                path: root.path.clone(),
                root_path: root.path.clone(),
                repository_key,
                repository_root,
                git_marker: false,
                estimated_bytes: root.estimated_bytes,
                estimated_inodes: root.estimated_inodes,
                reason: "no worktree remains and no session keeps one here; the root holds only broker bookkeeping, which the next `broker start` rewrites".into(),
                marker_sha256,
            }];
        }
        return Vec::new();
    }
    root.reconciliation
        .entries
        .iter()
        .filter(|entry| entry.on_disk && !entry.git_registered && !entry.ledger_claimed)
        .map(|entry| StorageCandidate {
            kind: StorageCandidateKind::StrayDirectory,
            path: entry.path.clone(),
            root_path: root.path.clone(),
            repository_key: repository_key.clone(),
            repository_root: repository_root.clone(),
            git_marker: entry.git_marker,
            estimated_bytes: entry.estimated_bytes,
            estimated_inodes: entry.estimated_inodes,
            reason: if entry.git_marker {
                "directory has .git metadata but is absent from both Git worktree registrations and the session ledger".into()
            } else {
                "directory is absent from both Git worktree registrations and the session ledger".into()
            },
            marker_sha256: marker_sha256.clone(),
        })
        .collect()
}
