//! Applying the confirmed journal.

use super::*;

impl Broker {
    pub(in super::super) fn apply_confirmed_gc_journal(
        &mut self,
        journal: GcJournal,
        startup_budget_ms: u64,
    ) -> Result<Option<GcApplyReport>, BrokerOpError> {
        self.apply_confirmed_gc_journal_at(journal, startup_budget_ms, now_ms())
    }

    /// Resume a confirmed journal at `now_ms`, unless its last open-time
    /// resume failed deterministically on these exact journal bytes within
    /// the backoff window (`None`). Such a failure is remembered and returned
    /// once, naming the commands that finish or archive the journal; an
    /// unchanged failing journal then costs nothing on the commands that
    /// follow. A failure the next open may not repeat (a held GC lock, a busy
    /// database, I/O) is returned unchanged and arms nothing, as before.
    pub(in super::super) fn apply_confirmed_gc_journal_at(
        &mut self,
        journal: GcJournal,
        startup_budget_ms: u64,
        now_ms: i64,
    ) -> Result<Option<GcApplyReport>, BrokerOpError> {
        let journal_path = self.main_root().join(".aethyme/gc-journal.json");
        let record = self.store().meta_get(resume_backoff::FAILURE_KEY)?;
        let record = record.filter(|value| !value.is_empty());
        if let Some(fingerprint) = resume_backoff::journal_fingerprint(&journal_path)
            && resume_backoff::active(record.as_deref(), &fingerprint, now_ms)
        {
            crate::phase_telemetry::add("gc_journal_resume_backoff_skipped", Duration::ZERO);
            return Ok(None);
        }
        match self.gc_apply_bounded(&journal.digest, Some(startup_budget_ms)) {
            Ok(report) => {
                if record.is_some() {
                    crate::warn_unrecorded(
                        "clear the remembered GC journal resume failure",
                        self.store().meta_set(resume_backoff::FAILURE_KEY, ""),
                    );
                }
                Ok(Some(report))
            }
            Err(error) => {
                crate::phase_telemetry::add("gc_journal_resume_failed", Duration::ZERO);
                if !resume_backoff::is_deterministic(&error) {
                    return Err(error);
                }
                crate::phase_telemetry::add("gc_journal_resume_backoff_armed", Duration::ZERO);
                // Fingerprint the bytes left now: a partial run rewrites the
                // journal before it fails.
                if let Some(fingerprint) = resume_backoff::journal_fingerprint(&journal_path) {
                    let value = resume_backoff::failure_record(&fingerprint, now_ms);
                    crate::warn_unrecorded(
                        "remember the failed GC journal resume",
                        self.store().meta_set(resume_backoff::FAILURE_KEY, &value),
                    );
                }
                Err(BrokerOpError::GcJournalResumeFailed {
                    digest: journal.digest,
                    reason: error.to_string(),
                    retry_after_minutes: resume_backoff::RETRY_AFTER_MINUTES,
                })
            }
        }
    }

    pub(in super::super) fn request_recovery_for_rotation_debt(
        &mut self,
    ) -> Result<(), BrokerOpError> {
        let storage = self.storage_context();
        let cache_root_bindings = self.preparation_cache_root_bindings_for_maintenance()?;
        let probe_deadline = Instant::now() + PREPARATION_ROTATION_DEBT_PROBE_BUDGET;
        let probe = if let Some(resource_db_path) = storage.host_resource_db_path.as_deref() {
            if cache_root_bindings.is_empty() {
                crate::preparation::rotation_debt::DebtProbe::Unknown
            } else {
                let mut aggregate = crate::preparation::rotation_debt::DebtProbe::NoDebt;
                for binding in &cache_root_bindings {
                    let current = if binding.validate().is_ok() {
                        crate::preparation::probe_rotation_recovery(
                            &binding.path,
                            binding.identity.as_deref(),
                            resource_db_path,
                            PREPARATION_ROTATION_DEBT_PROBE_MAX_ENTRIES,
                            probe_deadline,
                        )
                    } else {
                        crate::preparation::rotation_debt::DebtProbe::Unknown
                    };
                    aggregate = match (aggregate, current) {
                        (_, crate::preparation::rotation_debt::DebtProbe::Unknown)
                        | (crate::preparation::rotation_debt::DebtProbe::Unknown, _) => {
                            crate::preparation::rotation_debt::DebtProbe::Unknown
                        }
                        (_, crate::preparation::rotation_debt::DebtProbe::Pending)
                        | (crate::preparation::rotation_debt::DebtProbe::Pending, _) => {
                            crate::preparation::rotation_debt::DebtProbe::Pending
                        }
                        _ => crate::preparation::rotation_debt::DebtProbe::NoDebt,
                    };
                    if aggregate == crate::preparation::rotation_debt::DebtProbe::Unknown {
                        break;
                    }
                }
                aggregate
            }
        } else {
            crate::preparation::rotation_debt::DebtProbe::Unknown
        };
        if probe == crate::preparation::rotation_debt::DebtProbe::NoDebt
            || self.artifact_sweep_recovery_requested()?
        {
            return Ok(());
        }
        // Keep one durable request pending while the root is Pending or
        // Unknown. Do not bump its generation on every ordinary open: a
        // previous worker may have intentionally set retry backoff after
        // making no progress.
        self.persist_artifact_sweep_recovery_request()
    }
}
