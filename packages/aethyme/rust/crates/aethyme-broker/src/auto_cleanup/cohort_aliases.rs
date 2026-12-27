//! Keeping the filesystem aliases of cohorts current.

use super::*;

impl Broker {
    /// Start or resume one complete, bounded-by-deadline filesystem alias
    /// refresh. This is called once per maintenance pass; proof lookups only
    /// consume the resulting lap and never rewind it. Production lanes use
    /// the resume-only or paced variants; tests drive a full lap with it.
    #[cfg(test)]
    pub(crate) fn refresh_cleanup_cohort_aliases(
        &mut self,
        deadline: Option<Instant>,
    ) -> Result<Option<crate::store::cleanup_cohort::CleanupCohortScanState>, BrokerOpError> {
        self.store().begin_cleanup_cohort_alias_refresh(
            crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
            now_ms(),
        )?;
        Ok(self.complete_cleanup_cohort_scan(deadline, false)?.state)
    }

    /// [`Self::refresh_cleanup_cohort_aliases`] with every page paced by the
    /// installed unattended pacer (the compaction lane of the detached
    /// worker), also saying whether the pacer stopped the lap for memory
    /// pressure. Without an installed pacer it never waits.
    ///
    /// Only `may_rewind` lets it start a new lap over a complete one; a
    /// walker that chose to drain dirty rows or finish a lap from state it
    /// read earlier passes `false`, so a lap another walker completed
    /// meanwhile is kept.
    pub(crate) fn refresh_cleanup_cohort_aliases_paced(
        &mut self,
        deadline: Option<Instant>,
        may_rewind: bool,
    ) -> Result<CleanupCohortScanProgress, BrokerOpError> {
        let namespace = crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE;
        if may_rewind {
            self.store()
                .begin_cleanup_cohort_alias_refresh(namespace, now_ms())?;
        } else {
            self.store()
                .resume_cleanup_cohort_alias_refresh(namespace, now_ms())?;
        }
        self.complete_cleanup_cohort_scan(deadline, true)
    }

    /// Resume an unfinished lap or drain dirty rows without ever starting a
    /// new lap over a complete one (unpaced).
    pub(super) fn resume_cleanup_cohort_aliases(
        &mut self,
        deadline: Option<Instant>,
    ) -> Result<Option<crate::store::cleanup_cohort::CleanupCohortScanState>, BrokerOpError> {
        self.store().resume_cleanup_cohort_alias_refresh(
            crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
            now_ms(),
        )?;
        Ok(self.complete_cleanup_cohort_scan(deadline, false)?.state)
    }

    /// Recheck every registered raw session path with filesystem-only
    /// canonical and Git-directory resolution while the lifecycle lock is
    /// held. A symlink retarget does not change SQLite revisions, so a cached
    /// alias index alone cannot authorize a destructive pass.
    pub(crate) fn cleanup_cohort_filesystem_aliases_match(
        &mut self,
        expected_alias_refresh_generation: i64,
        deadline: Option<Instant>,
    ) -> Result<bool, BrokerOpError> {
        let namespace = crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE;
        let Some(before) = self.store().cleanup_cohort_scan_state(namespace)? else {
            return Ok(false);
        };
        if !before.complete
            || before.unresolved_rows != 0
            || before.pending_dirty_rows != 0
            || before.alias_refresh_generation != expected_alias_refresh_generation
            || deadline_expired(deadline)
        {
            return Ok(false);
        }
        let authority_before = self.store().cleanup_authority_revisions()?;
        let mut after_session_id = 0;
        let mut resolved_paths = std::collections::HashMap::<String, ResolvedWorktreePath>::new();
        loop {
            if deadline_expired(deadline) {
                return Ok(false);
            }
            let rows =
                self.store()
                    .cleanup_cohort_indexed_rows_page(namespace, after_session_id, 32)?;
            if rows.is_empty() {
                break;
            }
            for row in &rows {
                if deadline_expired(deadline) {
                    return Ok(false);
                }
                if row.resolution_error.is_some() {
                    self.store()
                        .mark_cleanup_cohort_rows_dirty(namespace, &[row.session_id])?;
                    return Ok(false);
                }
                let current = resolved_paths
                    .entry(row.raw_path.clone())
                    .or_insert_with(|| ResolvedWorktreePath::resolve(Path::new(&row.raw_path)));
                if !current.resolution_errors.is_empty()
                    || current.canonical_or_raw.to_str() != Some(row.canonical_path.as_str())
                    || current.git_dir.as_deref().and_then(Path::to_str) != row.git_dir.as_deref()
                {
                    self.store()
                        .mark_cleanup_cohort_rows_dirty(namespace, &[row.session_id])?;
                    return Ok(false);
                }
                after_session_id = row.session_id;
            }
        }
        if deadline_expired(deadline)
            || self.store().cleanup_authority_revisions()? != authority_before
        {
            return Ok(false);
        }
        Ok(self
            .store()
            .cleanup_cohort_scan_state(namespace)?
            .is_some_and(|current| {
                current.complete
                    && current.unresolved_rows == 0
                    && current.pending_dirty_rows == 0
                    && current.alias_refresh_generation == expected_alias_refresh_generation
            }))
    }
}
