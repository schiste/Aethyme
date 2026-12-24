//! Reuse a session for a follow-up task.

use super::*;

impl BrokerStore {
    /// Point an existing session at a follow-up task: new task text (when
    /// given), an optional explicitly-safe diff-base refresh, and activity
    /// touched. Plain active reuse preserves the ownership boundary.
    /// Emits `session.reused`.
    pub fn reuse_session(
        &mut self,
        id: i64,
        task: Option<&str>,
        diff_base: Option<&str>,
        agent_identity: Option<&str>,
    ) -> Result<Session, BrokerError> {
        self.reuse_session_with_leases(id, task, diff_base, agent_identity, &[])
    }

    pub fn reuse_session_with_leases(
        &mut self,
        id: i64,
        task: Option<&str>,
        diff_base: Option<&str>,
        agent_identity: Option<&str>,
        planned_paths: &[String],
    ) -> Result<Session, BrokerError> {
        self.reuse_session_with_context_and_leases(
            id,
            task,
            diff_base,
            agent_identity,
            &SessionContext::default(),
            planned_paths,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn reuse_session_with_context_and_leases(
        &mut self,
        id: i64,
        task: Option<&str>,
        diff_base: Option<&str>,
        agent_identity: Option<&str>,
        context: &SessionContext,
        planned_paths: &[String],
    ) -> Result<Session, BrokerError> {
        self.reuse_session_with_context_and_leases_and_base_observation(
            super::super::SessionReuseOptions {
                id,
                task,
                diff_base,
                agent_identity,
                context,
                planned_paths,
                base_observation: None,
            },
        )
    }

    pub(crate) fn reuse_session_with_context_and_leases_and_base_observation(
        &mut self,
        options: super::super::SessionReuseOptions<'_>,
    ) -> Result<Session, BrokerError> {
        let super::super::SessionReuseOptions {
            id,
            task,
            diff_base,
            agent_identity,
            context,
            planned_paths,
            base_observation,
        } = options;
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE sessions SET task = COALESCE(?2, task), diff_base = COALESCE(?3, diff_base),
                                 agent_identity = COALESCE(?4, agent_identity),
                                 repository_name = COALESCE(?5, repository_name),
                                 tab_name = CASE WHEN short_name IS NULL
                                                 THEN COALESCE(?6, tab_name)
                                                 ELSE tab_name END,
                                 ai_provider = COALESCE(?7, ai_provider),
                                 short_name = COALESCE(?8, short_name),
                                 status = 'active', last_activity_at = ?9,
                                 updated_at = MAX(updated_at + 1, ?9)
             WHERE id = ?1 AND status != 'cleaned'",
            params![
                id,
                task,
                diff_base,
                agent_identity,
                context.repository_name,
                context.tab_name,
                context.ai_provider,
                context.short_name,
                now,
            ],
        )?;
        if changed == 0 {
            return Err(BrokerError::SessionNotFound(id));
        }
        if let Some(base_observation) = base_observation {
            write_session_base_observation(&tx, id, base_observation)?;
        }
        insert_event(
            &tx,
            now,
            crate::events::SESSION_REUSED,
            Some(id),
            Some(&crate::events::session_reused_payload(task, diff_base)),
        )?;
        insert_session_context_event(&tx, id, context, now)?;
        insert_planned_explicit_leases(&tx, id, planned_paths, now)?;
        tx.commit()?;
        self.session(id)
    }
}
