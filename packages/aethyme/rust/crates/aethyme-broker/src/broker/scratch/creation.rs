//! Creating a session's scratch and command temporaries.

use super::*;

impl Broker {
    /// The session's scratch directory, created when it has none (or the
    /// recorded one is gone) and the session is open with its checkout in a
    /// broker-owned pool. Never fails the caller: an unavailable directory is
    /// reported with its reason.
    pub(crate) fn ensure_session_scratch(&self, session_id: i64) -> SessionScratch {
        let session = match self.store_ref().session(session_id) {
            Ok(session) => session,
            Err(error) => {
                return SessionScratch::unavailable(format!("session lookup failed: {error}"));
            }
        };
        if let Some(record) = self.current_scratch_record(session_id) {
            match crate::session_scratch::verify(&record) {
                Ok(_) => {
                    let path = record.path();
                    crate::session_scratch::remember_for_commands(session_id, &path);
                    crate::phase_telemetry::add("session_scratch_existing", Duration::ZERO);
                    return SessionScratch::available(path);
                }
                Err(Refusal::Missing) if crate::session_scratch::pool_unavailable(&record) => {
                    // The volume is not mounted: the directory is out of
                    // reach, not gone. Keep the record (the retirement lane
                    // applies the same rule) and make nothing new.
                    crate::phase_telemetry::add(
                        "session_scratch_unavailable_pool_unavailable",
                        Duration::ZERO,
                    );
                    return SessionScratch::unavailable(format!(
                        "the volume holding the recorded scratch directory {} is not available; the record is kept",
                        record.path().display()
                    ));
                }
                Err(Refusal::Missing) => {
                    // Removed by hand: forget it and make a fresh one below.
                    self.forget_scratch_record(&record);
                    crate::phase_telemetry::add("session_scratch_recreated", Duration::ZERO);
                }
                Err(Refusal::IdentityChanged | Refusal::CrossesDevice)
                    if self.reidentify_scratch_record(&record).is_some() =>
                {
                    let path = record.path();
                    crate::session_scratch::remember_for_commands(session_id, &path);
                    return SessionScratch::available(path);
                }
                Err(refusal) => {
                    return SessionScratch::unavailable(format!(
                        "the recorded scratch directory {} is refused ({}); it is kept for review",
                        record.path().display(),
                        refusal.code()
                    ));
                }
            }
        }
        if session.status.is_closed() || session.cleanup_state != crate::SessionCleanupState::Open {
            return SessionScratch::unavailable("the session is closed");
        }
        let worktree = Path::new(&session.worktree_path);
        let Some(pool) = self.trash_pool_for(&session, worktree) else {
            crate::phase_telemetry::add("session_scratch_unavailable_not_in_pool", Duration::ZERO);
            return SessionScratch::unavailable(
                "the session's checkout is not in a broker-owned worktree pool (adopted checkouts get none)",
            );
        };
        let record = match crate::session_scratch::create(&pool, session_id) {
            Ok(record) => record,
            Err(error) => {
                crate::phase_telemetry::add("session_scratch_create_failed", Duration::ZERO);
                return SessionScratch::unavailable(format!("cannot create it: {error}"));
            }
        };
        let path = record.path();
        let key = record.key();
        let stored = self.update_meta_json(
            SESSION_SCRATCH_RECORDS_KEY,
            |records: &mut ScratchRecords| {
                records.insert(key.clone(), record.clone());
            },
        );
        if let Err(error) = stored {
            // Never leave a directory nothing would retire: it is empty, so
            // one `rmdir` undoes it.
            crate::warn_unrecorded(
                "remove an unrecorded scratch directory",
                std::fs::remove_dir(&path),
            );
            crate::phase_telemetry::add("session_scratch_record_failed", Duration::ZERO);
            return SessionScratch::unavailable(format!("cannot record it: {error}"));
        }
        crate::session_scratch::remember_for_commands(session_id, &path);
        SessionScratch::available(path)
    }

    /// The variable naming the session's scratch directory, for a command
    /// the broker runs for it (created on first use for a session started
    /// before scratch directories existed). Empty when it has none. The
    /// temp-directory variables (`TMPDIR`, `TMP`, `TEMP`) are deliberately
    /// left alone: see [`crate::session_scratch`].
    pub(crate) fn session_scratch_environment(&self, session_id: i64) -> Option<(String, String)> {
        let path = self.ensure_session_scratch(session_id).path?;
        Some((
            crate::session_scratch::SESSION_SCRATCH_ENV.to_owned(),
            path.to_string_lossy().into_owned(),
        ))
    }

    /// A temp directory for one command the broker runs for the session
    /// ([`crate::command_temp`]): `None` when the repository opted out, the
    /// session has no scratch directory, or the command keeps the inherited
    /// temp folder (each counted). Dropping it ends the run.
    pub(crate) fn command_temp_for_session(
        &self,
        session_id: i64,
    ) -> Option<crate::command_temp::CommandTemp> {
        let _span = crate::phase_telemetry::span("command_temp_prepare");
        if !self.remember_command_temp_policy(session_id) {
            crate::phase_telemetry::add("command_temp_opted_out", Duration::ZERO);
            return None;
        }
        let Some(scratch) = self.ensure_session_scratch(session_id).path else {
            crate::phase_telemetry::add("command_temp_no_scratch", Duration::ZERO);
            return None;
        };
        // Temp writes land on the pool's volume: below the gate headroom
        // (the classifier the storage sweeps use) the command keeps the
        // inherited temp folder.
        if crate::command_temp::pressured(crate::disk_headroom::available_headroom(&scratch)) {
            crate::phase_telemetry::add("command_temp_skipped_pressure", Duration::ZERO);
            return None;
        }
        crate::command_temp::CommandTemp::create(&scratch)
    }

    /// Read the repository's `[command_temp]` policy and remember it for the
    /// commands this process spawns for `session_id` (gates); true when on.
    /// Also asks for the retirement run when the session's finished runs
    /// are past their threshold.
    pub(crate) fn remember_command_temp_policy(&self, session_id: i64) -> bool {
        let enabled = crate::command_temp::CommandTempPolicy::load(self.main_root()).enabled;
        crate::command_temp::remember_enabled(session_id, enabled);
        crate::node_compile_cache::remember_for_session(session_id, self.main_root());
        self.request_retirement_for_command_temps(session_id);
        enabled
    }
}
