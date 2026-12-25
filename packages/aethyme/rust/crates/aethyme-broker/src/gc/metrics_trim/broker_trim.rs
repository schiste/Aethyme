//! The broker's due trim of the command log.

use super::*;

impl crate::Broker {
    /// Trim `.aethyme/logs/command-metrics.jsonl` to `command_metrics_days`
    /// when an unattended trim is due (at most daily; on the next run after
    /// staging ran out of budget with its progress recorded; 30 minutes
    /// after any other outcome that did not finish). The cutoff is the one a
    /// GC plan made today would review. Staging stops by `deadline` (the
    /// calling run's) or after [`UNATTENDED_TRIM_BUDGET`]; with less than
    /// [`UNATTENDED_TRIM_MIN_BUDGET`] left the trim waits for a later run.
    /// Best effort: a failure is warned about and retried.
    pub(crate) fn trim_command_metrics_log_if_due(&self, deadline: Instant) {
        let store = self.store_ref();
        if store.is_read_only() {
            return;
        }
        let now_ms = crate::clock::epoch_ms();
        let recorded_next_due = store.meta_get(UNATTENDED_TRIM_NEXT_DUE_KEY).ok().flatten();
        let next_due = recorded_next_due
            .as_deref()
            .and_then(|value| value.parse().ok());
        if !unattended_trim_due(next_due, now_ms) {
            crate::phase_telemetry::add("command_metrics_trim_not_due", Duration::ZERO);
            return;
        }
        let budget = deadline
            .saturating_duration_since(Instant::now())
            .min(UNATTENDED_TRIM_BUDGET);
        if budget < UNATTENDED_TRIM_MIN_BUDGET {
            // Due, but not this run: the next due time is left as it is.
            crate::phase_telemetry::add("command_metrics_trim_no_time_this_run", Duration::ZERO);
            return;
        }
        let policy = match crate::load_retention_policy(self.main_root()) {
            Ok(policy) => policy,
            Err(error) => {
                crate::warn_unrecorded::<(), _>("load the command metrics retention", Err(error));
                return;
            }
        };
        let record_next_due = |due_in_ms: i64| {
            crate::warn_unrecorded(
                "record when the command metrics log is next trimmed",
                store.meta_set(
                    UNATTENDED_TRIM_NEXT_DUE_KEY,
                    &now_ms.saturating_add(due_in_ms).to_string(),
                ),
            );
        };
        // Claimed before the trim, atomically, so a worker that stops
        // mid-trim, or a second worker meanwhile, does not start another at
        // once: two would otherwise resume into the same temporary.
        let claimed = store.meta_compare_and_set(
            UNATTENDED_TRIM_NEXT_DUE_KEY,
            recorded_next_due.as_deref(),
            &now_ms.saturating_add(UNATTENDED_TRIM_RETRY_MS).to_string(),
        );
        match claimed {
            Ok(true) => {}
            Ok(false) => {
                crate::phase_telemetry::add(
                    "command_metrics_trim_claimed_elsewhere",
                    Duration::ZERO,
                );
                return;
            }
            Err(error) => {
                crate::warn_unrecorded::<(), _>("claim the command metrics trim", Err(error));
                return;
            }
        }
        let _span = crate::phase_telemetry::span("command_metrics_trim");
        let main_root = self.main_root();
        let path = main_root.join(crate::retention::COMMAND_METRICS_LOG);
        let age_cutoff = super::super::cutoff(
            super::super::utc_day_floor_ms(now_ms),
            policy.command_metrics_days,
        );
        // A log over the byte cap is staged once, at the later of the age
        // cutoff and the cutoff that keeps about the target's worth of rows.
        let cap_cutoff = match byte_cap_cutoff_if_over(
            &path,
            COMMAND_METRICS_MAX_BYTES,
            COMMAND_METRICS_TARGET_BYTES,
        ) {
            Ok(cap_cutoff) => cap_cutoff,
            Err(error) => {
                crate::warn_unrecorded::<(), _>("locate the command metrics byte cap", Err(error));
                None
            }
        };
        let cutoff = cap_cutoff.map_or(age_cutoff, |cap| cap.max(age_cutoff));
        let recorded_resume = store
            .meta_get(UNATTENDED_TRIM_RESUME_KEY)
            .ok()
            .flatten()
            .filter(|value| !value.is_empty());
        // A record older than a day is not resumed: its temporary goes and
        // staging starts over (the outcome below clears or replaces it).
        let resume = recorded_resume
            .as_deref()
            .and_then(StagingResume::parse)
            .filter(|resume| !expire_resume_if_old(resume, &path, now_ms));
        let started = Instant::now();
        let (result, resumed_from_bytes) = match trim_expired_rows_resuming(
            main_root,
            &path,
            cutoff,
            started + budget,
            resume.as_ref(),
        ) {
            Ok((trim, resumed_from_bytes)) => (Ok(trim), resumed_from_bytes),
            Err(error) => (Err(error), 0),
        };
        record_unattended_trim(&result, resumed_from_bytes, started.elapsed());
        record_byte_cap_trim(cap_cutoff, &result);
        // A new resume record replaces the old one; any other outcome
        // clears it (its temporary was resumed, published or removed).
        match &result {
            Ok(UnattendedTrim::BudgetExhausted {
                resume: Some(next), ..
            }) => crate::warn_unrecorded(
                "record where the command metrics trim resumes",
                store.meta_set(UNATTENDED_TRIM_RESUME_KEY, &next.to_json()),
            ),
            _ if recorded_resume.is_some() => crate::warn_unrecorded(
                "clear where the command metrics trim resumes",
                store.meta_set(UNATTENDED_TRIM_RESUME_KEY, ""),
            ),
            _ => {}
        }
        match &result {
            Ok(trim) => record_next_due(trim.next_due_in_ms()),
            Err(error) => {
                crate::warn_unrecorded::<(), _>("trim the command metrics log", Err(error));
            }
        }
    }
}
