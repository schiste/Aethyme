//! Public ways of adopting a checkout.

use super::*;

impl Broker {
    /// Register an existing worktree the user already launched an agent
    /// in. `worktree` may be any path inside it.
    pub fn adopt(&mut self, worktree: &Path, task: Option<&str>) -> Result<Session, BrokerOpError> {
        Ok(self
            .adopt_with(worktree, task, AdoptMode::New, None)?
            .session)
    }

    /// `adopt` with an explicit policy for the "this worktree already has
    /// a session" case (dogfood feedback 2026-07-14: the bare constraint
    /// error left no obvious follow-up path).
    ///
    /// `agent_identity` is the `Name <email>` the session's agent is
    /// credited under on the promote commit; `None` leaves it unknown.
    pub fn adopt_with(
        &mut self,
        worktree: &Path,
        task: Option<&str>,
        mode: AdoptMode,
        agent_identity: Option<&str>,
    ) -> Result<AdoptReport, BrokerOpError> {
        self.adopt_with_options(worktree, task, AdoptOptions::new(mode), agent_identity)
    }

    pub fn adopt_with_options(
        &mut self,
        worktree: &Path,
        task: Option<&str>,
        options: AdoptOptions,
        agent_identity: Option<&str>,
    ) -> Result<AdoptReport, BrokerOpError> {
        self.adopt_with_options_and_context(
            worktree,
            task,
            options,
            agent_identity,
            SessionContext::default(),
        )
    }

    pub fn adopt_with_options_and_context(
        &mut self,
        worktree: &Path,
        task: Option<&str>,
        options: AdoptOptions,
        agent_identity: Option<&str>,
        context: SessionContext,
    ) -> Result<AdoptReport, BrokerOpError> {
        let reuse = options.mode == AdoptMode::Reuse;
        let report = self.adopt_with_options_and_context_inner(
            worktree,
            task,
            options,
            agent_identity,
            context,
        )?;
        // Was this checkout closed early by the idle rule only hours ago?
        // Then its session was still wanted: counted, and shown in `broker
        // status`. Keyed by the checkout, so a retired checkout reused as a
        // new session counts too.
        if reuse {
            crate::stale_session_policy::record_resume_after_early_close(
                self.store(),
                &report.session.worktree_path,
                crate::clock::epoch_ms(),
            );
        }
        Ok(report)
    }
}
