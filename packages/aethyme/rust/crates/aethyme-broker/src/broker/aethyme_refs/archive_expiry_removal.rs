//! Removing expired recovery archives.

use super::*;

impl crate::Broker {
    /// Remove the recovery archives older than 30 days that nothing holds,
    /// and release their prerequisite refs. Returns how many went.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn expire_archives(
        &self,
        young_tombstone_archives: Option<&BTreeSet<PathBuf>>,
        cursor: &mut Cursor,
        limits: Limits,
        now: i64,
        deadline: Instant,
        sessions: &mut Sessions<'_>,
        report: &mut AethymeRefsReport,
    ) -> usize {
        use crate::SessionCleanupState as State;
        let _span = crate::phase_telemetry::span("ref_backlog_aethyme_archives");
        let step_deadline = deadline.min(Instant::now() + ARCHIVE_STEP_BUDGET);
        let resume = cursor.archives_after.as_deref().map(Path::new);
        let scan = match self.recovery_archive_listing(step_deadline, resume, &|_| true) {
            Ok(scan) => scan,
            Err(_) => {
                report.rule.skip("archive_listing_failed");
                return 0;
            }
        };
        cursor.archives_after = (scan.skipped_by_budget > 0)
            .then_some(scan.last_listed.as_ref())
            .flatten()
            .map(|path| path.to_string_lossy().into_owned());
        let mut removed = 0usize;
        let mut stopped = false;
        for archive in &scan.owned {
            report.examine(Kind::Archive);
            if !expired(archive.created_at_ms, now) {
                report.keep(Kind::Archive, "young");
                continue;
            }
            if archive
                .minimum_archive_retention_ms
                .is_some_and(|minimum| minimum > EXPIRY_MS as u64)
            {
                report.keep(Kind::Archive, "minimum_retention");
                continue;
            }
            match sessions.get(archive.session_id) {
                None => {
                    report.keep(Kind::Archive, "session_unknown");
                    continue;
                }
                Some(session) if session.cleanup_state == State::Open => {
                    report.keep(Kind::Archive, "session_open");
                    continue;
                }
                Some(_) => {}
            }
            if crate::storage_ledger::keep_marker(&archive.path).exists() {
                report.keep(Kind::Archive, "kept_by_owner");
                continue;
            }
            // Unknown tombstones: none may be skipped, so the archive stays.
            if young_tombstone_archives.is_none_or(|named| named.contains(&archive.path)) {
                report.keep(Kind::Archive, "tombstone_young");
                continue;
            }
            if stopped || removed >= limits.archives_per_pass || Instant::now() >= step_deadline {
                report.keep(Kind::Archive, "pass_cap");
                stopped = true;
                continue;
            }
            let gate = match self.deletion_gate(deadline) {
                Ok(gate) => gate,
                Err(why) => {
                    report.rule.skip(why);
                    stopped = true;
                    report.keep(Kind::Archive, "pass_cap");
                    continue;
                }
            };
            match self.expire_archive(archive, deadline) {
                Ok(()) => {
                    removed += 1;
                    report.removed(Kind::Archive, 1);
                }
                Err(_) => report.keep(Kind::Archive, "proof_failed"),
            }
            drop(gate);
        }
        removed
    }

    /// Remove one archive: re-proved in full under the lifecycle claim (a
    /// reuse restoring from it waits for the claim, then finds it gone and
    /// recreates from the branch), the manifest last, then its prerequisite
    /// refs.
    fn expire_archive(
        &self,
        archive: &crate::cleanup_resolve::OwnedRecoveryArchive,
        deadline: Instant,
    ) -> Result<(), String> {
        let Some(_claim) = self
            .try_claim_worktree_lifecycle("retire")
            .map_err(|error| error.to_string())?
        else {
            return Err("another checkout lifecycle operation is running".into());
        };
        if crate::storage_ledger::keep_marker(&archive.path).exists() {
            return Err("kept by the owner's marker".into());
        }
        let current = self.owned_recovery_archive_with(
            &archive.path,
            &self.inspected_recovery_archive_roots(),
            crate::cleanup_resolve::ArchiveProof::Full {
                deadline: Some(deadline),
            },
        )?;
        if current.session_id != archive.session_id || current.head != archive.head {
            return Err("names a different session or head than the listing".into());
        }
        if self
            .store_ref()
            .session(current.session_id)
            .is_ok_and(|session| session.cleanup_state == crate::SessionCleanupState::Open)
        {
            return Err("its session is open".into());
        }
        match crate::gc::remove_condemned_tree(
            &current.path,
            Some(crate::cleanup_resolve::MANIFEST_FILE),
            Some(deadline.max(Instant::now() + ARCHIVE_REMOVAL_GRACE)),
        ) {
            Ok(crate::gc::TreeRemoval::Complete) => {}
            Ok(crate::gc::TreeRemoval::Interrupted) => {
                return Err("removal interrupted at the deadline".into());
            }
            Err(error) => return Err(error.to_string()),
        }
        if std::fs::symlink_metadata(&current.path).is_ok() {
            return Err("archive removal could not be verified".into());
        }
        self.release_recovery_archive_prerequisite_refs_after_removal(&current)
    }
}
