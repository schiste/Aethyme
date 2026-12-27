//! Listing archives within a time allowance.

use super::*;

impl Broker {
    /// Every archive classified from cheap metadata only (directory
    /// listing, manifest, session record; no content is read or hashed),
    /// stopping at [`LISTING_SHARE`] of what `deadline` leaves once the
    /// directory entries are read. Entries for which `has_size` is false go
    /// first, within [`LISTING_FIRST_SHARE`]. The rest starts after
    /// `resume_after` (the last archive an earlier, interrupted listing
    /// reached) and wraps, so a listing that keeps hitting its deadline
    /// still reaches every archive over several runs; entries listed first
    /// do not move that cursor. Anything acted on must be proven again
    /// with [`Self::owned_recovery_archive`] first.
    pub(crate) fn recovery_archive_listing(
        &self,
        deadline: Instant,
        resume_after: Option<&Path>,
        has_size: HasSize<'_>,
    ) -> Result<RecoveryArchiveScan, BrokerOpError> {
        self.recovery_archive_scan(
            ArchiveProof::Metadata,
            Some((deadline, has_size)),
            resume_after,
        )
    }

    pub(super) fn recovery_archive_scan(
        &self,
        proof: ArchiveProof,
        bounded: Option<(Instant, HasSize<'_>)>,
        resume_after: Option<&Path>,
    ) -> Result<RecoveryArchiveScan, BrokerOpError> {
        let roots = self.inspected_recovery_archive_roots();
        let entries_span = crate::phase_telemetry::span("recovery_archive_listing_entries");
        let host_root = self.recovery_archive_root()?;
        let mut unowned = Vec::new();
        // Host state first, then the pool side, each in name order.
        let mut paths = archive_entries_under(&host_root, &mut unowned);
        let pool_root = self.pool_recovery_archive_root(false);
        if let Some(pool) = &pool_root {
            paths.extend(archive_entries_under(pool, &mut unowned));
        }
        let storage_roots = self.storage_recovery_archive_dirs();
        for storage in &storage_roots {
            paths.extend(archive_entries_under(storage, &mut unowned));
        }
        let root_failures = unowned.len();
        drop(entries_span);
        let start = resume_after.map_or(0, |cursor| listing_resume_index(&paths, cursor));
        paths.rotate_left(start);
        let mut owned = Vec::new();
        let mut classify = |path: &Path| {
            crate::phase_telemetry::add("recovery_archive_listed", Duration::ZERO);
            match self.owned_recovery_archive_with(path, &roots, proof) {
                Ok(archive) => owned.push(archive),
                Err(reason) => unowned.push((path.to_path_buf(), reason)),
            }
        };
        // The shares are taken here, after the roots are inspected and the
        // entries read: a slow start shortens the listing, never to nothing
        // while `deadline` is not reached.
        let share = |(numerator, denominator): (u32, u32)| {
            bounded.map(|(deadline, _)| {
                let now = Instant::now();
                now + deadline.saturating_duration_since(now) * numerator / denominator
            })
        };
        let deadline = share(LISTING_SHARE);
        let first_deadline = share(LISTING_FIRST_SHARE);
        let mut listed_first = std::collections::HashSet::new();
        if let Some((_, has_size)) = bounded {
            for path in paths.iter().filter(|path| !has_size(path)) {
                if first_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    break;
                }
                classify(path);
                listed_first.insert(path.clone());
            }
        }
        paths.retain(|path| !listed_first.contains(path));
        let mut last_listed = None;
        let mut not_listed = Vec::new();
        let mut paths = paths.into_iter();
        for (rotated, path) in paths.by_ref().enumerate() {
            if deadline.is_some_and(|deadline| {
                Instant::now() >= deadline || listing_stopped_for_test(rotated)
            }) {
                crate::phase_telemetry::add("recovery_archive_listing_budget_stop", Duration::ZERO);
                not_listed.push(path);
                break;
            }
            classify(&path);
            last_listed = Some(path);
        }
        not_listed.extend(paths);
        Ok(RecoveryArchiveScan {
            root: host_root,
            pool_root,
            storage_roots,
            owned,
            unowned,
            root_failures,
            skipped_by_budget: not_listed.len(),
            not_listed,
            last_listed,
            listed_first: listed_first.len(),
        })
    }
}

/// Where a listing resumes in `paths` (in listing order) after `cursor`:
/// just after it when it is still there, else at the first path after it
/// by name, else from the start.
fn listing_resume_index(paths: &[PathBuf], cursor: &Path) -> usize {
    if let Some(index) = paths.iter().position(|path| path == cursor) {
        return (index + 1) % paths.len().max(1);
    }
    paths
        .iter()
        .position(|path| path.as_path() > cursor)
        .unwrap_or(0)
}

/// How long one cleanup `git status` listing (the eligibility status and
/// the archive inventory's untracked listing) may take. Any enclosing Git
/// deadline still applies.
pub(crate) fn cleanup_listing_allowance() -> std::time::Duration {
    std::time::Duration::from_secs(15)
}
