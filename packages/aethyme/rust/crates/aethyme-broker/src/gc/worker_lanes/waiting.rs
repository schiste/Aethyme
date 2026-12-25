//! Leaving work to another caller.

use super::*;

impl Broker {
    /// The wait recorded by [`Self::worker_left_to_unsandboxed_command`].
    pub(in super::super) fn sandboxed_worker_wait(&self) -> Option<i64> {
        self.store_ref()
            .meta_get(SANDBOXED_WORKER_WAIT_KEY)
            .ok()
            .flatten()
            .and_then(|since| since.parse().ok())
    }

    /// Whether this command is sandboxed and leaves the due worker to one
    /// that is not. The request stays durable. The wait is bounded, so a
    /// repository used only from sandboxes still gets the lanes that work
    /// there: every launch ends the wait, so one past its bound was ended by
    /// nobody, however long ago it began. One from a later clock starts over.
    pub(in super::super) fn worker_left_to_unsandboxed_command(&self, now: i64) -> bool {
        if !crate::sandbox_context::current_process_sandboxed() {
            return false;
        }
        match self.sandboxed_worker_wait().map(|since| now - since) {
            Some(waited) if (0..SANDBOXED_WORKER_WAIT_MS).contains(&waited) => true,
            Some(waited) if waited >= SANDBOXED_WORKER_WAIT_MS => false,
            // A wait that cannot be recorded would never end.
            _ => self
                .store_ref()
                .meta_set(SANDBOXED_WORKER_WAIT_KEY, &now.to_string())
                .is_ok(),
        }
    }

    /// Whether pacing skips this admission: only soft lanes asked for it, the
    /// last pass ended recently, and nothing new can have created work.
    pub(in super::super) fn unattended_pass_paced(&self, triggers: &[&'static str]) -> bool {
        // An empty list means a due lane without a trigger name: not paced.
        if triggers.is_empty() || triggers.iter().copied().any(pass_pacing::is_hard_trigger) {
            crate::phase_telemetry::add("gc_pass_pacing_bypassed_hard_trigger", Duration::ZERO);
            return false;
        }
        let _span = crate::phase_telemetry::span("worker_admission_pacing");
        let last = pass_pacing::read_last_pass(self.store_ref());
        let Some(current) = self.pass_pacing_fingerprint() else {
            return false;
        };
        let verdict = pass_pacing::decide(last.as_ref(), now_ms(), &current);
        crate::phase_telemetry::add(verdict.counter(), Duration::ZERO);
        matches!(verdict, pass_pacing::Verdict::Skip(_))
    }

    /// Whether this detached worker should start the trash catch-up lane:
    /// the worker environment, a durable repository past the post-boot
    /// hold, and `checkout_trash_catchup_needed` (a deletable entry, no lane
    /// process of this repository alive; another repository's live lane is
    /// waited for by ours).
    pub(in super::super) fn checkout_trash_catchup_wanted(&self, host_dir: Option<&Path>) -> bool {
        if !matches!(std::env::var(ARTIFACT_SWEEP_WORKER_ENV).as_deref(), Ok("1"))
            || crate::host_state::path_is_ephemeral(self.main_root())
            || artifact_worker_post_boot_hold_now().is_some()
        {
            return false;
        }
        self.checkout_trash_catchup_needed(host_dir)
    }
}
