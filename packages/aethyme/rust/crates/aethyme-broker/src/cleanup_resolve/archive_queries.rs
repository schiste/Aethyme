//! What is known about stored archives.

use super::*;

impl Broker {
    /// Whether every preserved root reached the primary checkout or upstream,
    /// and the archive holds no uncommitted changes. Schema-4 and older archives
    /// expose only HEAD; schema-5 archives also include recorded/current branch roots.
    pub(crate) fn recovery_archive_landed(&self, archive: &OwnedRecoveryArchive) -> bool {
        if archive.holds_uncommitted {
            return false;
        }
        let repo = self.repo_handle();
        let mut targets = Vec::new();
        if let Ok(primary) = repo.head_commit() {
            targets.push(primary);
        }
        if let Some((_upstream, head)) = repo.tracking_upstream() {
            targets.push(head);
        }
        !archive.recovery_roots.is_empty()
            && archive.recovery_roots.iter().all(|root| {
                targets.iter().any(|target| {
                    matches!(
                        crate::work_landed(repo, &root.object_id, target),
                        Ok(crate::LandingVerdict::Landed { .. })
                    )
                })
            })
    }

    /// The verified recovery archive root (one of
    /// [`Self::recovery_archive_roots`]) that `dir` lies directly under.
    pub(crate) fn recovery_archive_root_of(&self, dir: &Path) -> Result<PathBuf, String> {
        archive_root_among(dir, &self.inspected_recovery_archive_roots())
    }

    /// Every [`Self::recovery_archive_roots`] entry, inspected (the verified
    /// root, or why it is unusable). Resolving the roots plans the worktree
    /// root and reads configuration, so a scan does it once, not per archive.
    pub(crate) fn inspected_recovery_archive_roots(&self) -> Vec<Result<PathBuf, String>> {
        let _span = crate::phase_telemetry::span("recovery_archive_roots_inspect");
        self.recovery_archive_roots()
            .into_iter()
            .map(
                |configured_root| match inspect_archive_root(&configured_root) {
                    Ok(Some(root)) => Ok(root),
                    Ok(None) => Err(format!("{} is missing", configured_root.display())),
                    Err(error) => Err(format!("unsafe recovery archive root: {}", error.reason)),
                },
            )
            .collect()
    }

    /// Every archive in this repository's recovery archive directories (the
    /// pool-side one and the host state one), split into the ones the broker
    /// can vouch for and the rest (with why). `root` is the host state one.
    ///
    /// Fully verifies every archive: for an explicit, exhaustive review
    /// (`gc plan --full-scan`) only. Unattended and hot paths use
    /// [`Self::recovery_archive_listing`].
    pub(crate) fn recovery_archives(&self) -> Result<RecoveryArchiveScan, BrokerOpError> {
        self.recovery_archive_scan(ArchiveProof::Full { deadline: None }, None, None)
    }
}
