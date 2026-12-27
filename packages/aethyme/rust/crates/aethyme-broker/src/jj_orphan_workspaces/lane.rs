//! The background lane and the report.

use super::*;

impl crate::Broker {
    /// One bounded pass of the orphan rule. Cheap when off or not due: a
    /// config read and one meta read.
    pub(crate) fn run_jj_orphan_workspace_lane(&self) -> Option<JjOrphanWorkspaceReport> {
        let per_pass = configured_per_pass(self.main_root());
        if per_pass == 0 || !self.main_root().join(".jj").is_dir() {
            return None;
        }
        let now = crate::clock::epoch_ms();
        let due = self
            .store_ref()
            .meta_get(DUE_KEY)
            .ok()
            .flatten()
            .and_then(|text| text.parse::<i64>().ok())
            .is_none_or(|next| next <= now);
        let marker = due_marker(self.main_root());
        let requested = marker.exists();
        if !due && !requested {
            return None;
        }
        if requested {
            // Consumed before the pass: a forget failing during it asks again.
            crate::warn_unrecorded(
                "consume the JJ orphan workspace pass request",
                std::fs::remove_file(&marker),
            );
            crate::phase_telemetry::add("jj_orphan_workspace_pass_requested", Duration::ZERO);
        }
        let _span = crate::phase_telemetry::span("jj_orphan_workspace_pass");
        // Claim the slot first, so a pass that dies is not retried at once.
        crate::warn_unrecorded(
            "schedule the JJ orphan workspace rule",
            self.store_ref()
                .meta_set(DUE_KEY, &now.saturating_add(RETRY_INTERVAL_MS).to_string()),
        );
        let report = self.jj_orphan_workspace_pass(per_pass, false);
        let interval = if report.error.is_some()
            || matches!(
                report.skipped.as_deref(),
                Some("list_failed" | "session_lookup_failed" | "volume_unmounted")
            ) {
            RETRY_INTERVAL_MS
        } else if !report.forgotten.is_empty() || report.skipped.is_some() {
            BUSY_INTERVAL_MS
        } else {
            IDLE_INTERVAL_MS
        };
        crate::warn_unrecorded(
            "schedule the JJ orphan workspace rule",
            self.store_ref()
                .meta_set(DUE_KEY, &now.saturating_add(interval).to_string()),
        );
        if let Ok(text) = serde_json::to_string(&report) {
            crate::warn_unrecorded(
                "record the JJ orphan workspace pass",
                self.store_ref().meta_set(SUMMARY_KEY, &text),
            );
        }
        crate::phase_telemetry::attach(
            "jj_orphan_workspaces",
            serde_json::json!({
                "examined": report.examined,
                "orphans": report.orphans.len(),
                "forgotten": report.forgotten.len(),
                "forget_batches": report.forget_batches,
                "kept_by_reason": report.kept_by_reason,
                "skipped": report.skipped,
                "failed": report.error.is_some(),
            }),
        );
        Some(report)
    }

    /// What a pass would forget now, without forgetting anything: the JJ
    /// listing is a read (`--ignore-working-copy --at-op @`).
    pub fn jj_orphan_workspace_report(&self) -> JjOrphanWorkspaceReport {
        let per_pass = configured_per_pass(self.main_root());
        let mut report = self.jj_orphan_workspace_pass(per_pass, true);
        report.last_removal_forget_failure =
            std::fs::read_to_string(self.main_root().join(crate::vcs::LAST_FORGET_FAILURE_FILE))
                .ok()
                .map(|text| text.trim_end().to_string())
                .filter(|text| !text.is_empty());
        report
    }

    /// The checkout paths that may still come back with their JJ workspace:
    /// those of open sessions (active, idle or stale) whose checkout is not
    /// recorded as parked or moved into the trash by retirement. A closed
    /// session's checkout is only ever removed, and a parked or retired one
    /// is restored as a plain Git worktree without `.jj`, so none of them
    /// keeps its old workspace. An unreadable record removes nothing from the
    /// owners (every open session then keeps its path) and is counted.
    fn live_session_paths(&self) -> Result<Vec<PathBuf>, String> {
        let open = self
            .store_ref()
            .open_session_worktree_paths()
            .map_err(|error| error.to_string())?;
        let mut released =
            crate::broker::parked_session_ids_in(self.store_ref()).unwrap_or_else(|| {
                crate::phase_telemetry::add("jj_orphan_park_record_unreadable", Duration::ZERO);
                BTreeSet::new()
            });
        match crate::broker::retirement_trashed_session_ids_in(self.store_ref()) {
            Some(trashed) => released.extend(trashed),
            None => crate::phase_telemetry::add(
                "jj_orphan_retirement_record_unreadable",
                Duration::ZERO,
            ),
        }
        Ok(open
            .into_iter()
            .filter(|(id, _)| !released.contains(id))
            .map(|(_, path)| PathBuf::from(path))
            .collect())
    }

    fn jj_orphan_workspace_pass(&self, per_pass: usize, dry_run: bool) -> JjOrphanWorkspaceReport {
        let mut report = JjOrphanWorkspaceReport {
            at: crate::clock::epoch_ms(),
            dry_run,
            per_pass,
            ..JjOrphanWorkspaceReport::default()
        };
        if !self.main_root().join(".jj").is_dir() {
            report.skipped = Some("not_a_jj_repository".into());
            return report;
        }
        let workspaces = match list_workspaces(self.main_root()) {
            Ok(workspaces) => workspaces,
            Err(error) => {
                report.skipped = Some("list_failed".into());
                report.error = Some(error);
                return report;
            }
        };
        let probe = match self.live_session_paths() {
            Ok(paths) => HostProbe::new(paths),
            Err(error) => {
                report.skipped = Some("session_lookup_failed".into());
                report.error = Some(error);
                return report;
            }
        };
        plan(&workspaces, &probe, &mut report);
        if dry_run || report.orphans.is_empty() {
            return report;
        }
        let sessions = || self.live_session_paths();
        let mut forgetter = JjForgetter {
            main_root: self.main_root(),
            sessions: &sessions,
        };
        forget_orphans(
            &probe,
            &mut forgetter,
            per_pass,
            Instant::now() + PASS_BUDGET,
            &mut report,
        );
        report
    }
}
