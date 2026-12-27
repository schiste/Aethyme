//! Public ways of starting a supervised agent.

use super::*;

impl Broker {
    /// Create a worktree + branch for `task` and spawn `command` in it via
    /// `sh -c` with stdout/stderr teed to a log file. Returns the session;
    /// the child runs detached (the broker never owns the process beyond
    /// recording its PID).
    pub fn start_agent(
        &mut self,
        task: &str,
        command: &str,
        agent_identity: Option<&str>,
    ) -> Result<Session, BrokerOpError> {
        Ok(self
            .start_agent_report(task, command, agent_identity)?
            .session)
    }

    pub fn start_agent_report(
        &mut self,
        task: &str,
        command: &str,
        agent_identity: Option<&str>,
    ) -> Result<StartAgentReport, BrokerOpError> {
        self.start_agent_report_with_context(
            task,
            command,
            agent_identity,
            SessionContext::default(),
            None,
        )
    }

    pub fn start_agent_report_with_context(
        &mut self,
        task: &str,
        command: &str,
        agent_identity: Option<&str>,
        context: SessionContext,
        explicit_base: Option<&str>,
    ) -> Result<StartAgentReport, BrokerOpError> {
        self.start_agent_report_with_context_timed(
            task,
            command,
            agent_identity,
            context,
            explicit_base,
        )
        .map(|timed| timed.report)
    }
}
