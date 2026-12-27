//! Building with a check before finishing.

use super::*;

impl DockerExecutor {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_with_pre_finish_observer<F>(
        &self,
        store: &mut CollaborationStore,
        owner: &ControllerOwner,
        execution: &ExecutionSnapshot,
        attempt: &crate::local_budget::Attempt,
        cancel: &AtomicBool,
        before_finish: F,
    ) -> Result<BuildObservation, SupervisorError>
    where
        F: FnOnce(&Result<BuildObservation, SupervisorError>, &str),
    {
        active(store, owner, execution)?;
        let policy = self.resource_policy()?;
        let generation: String = store
            .read_connection()
            .query_row("SELECT lower(hex(randomblob(32)))", [], |r| r.get(0))
            .map_err(target::TargetError::from)?;
        let envelope = crate::execution_resources::build_envelope(execution)?;
        let mut run = crate::execution_resources::Run::admit(
            policy,
            store,
            owner,
            execution,
            attempt,
            generation.clone(),
            self.cli.endpoint.clone(),
            envelope,
        )?;
        let result = self.build_inner(
            store,
            owner,
            execution,
            cancel,
            generation,
            crate::execution_resources::Admission::Bound(&mut run),
            Some(attempt),
        );
        if run
            .journal
            .objects
            .iter()
            .all(|object| object.removed && object.id.is_some())
        {
            run.cleaned()?;
            before_finish(&result, &run.journal.run);
            run.finish(
                store,
                owner,
                attempt,
                &format!("{:?}", result.as_ref().map(|v| v.outcome())),
            )?;
        } else {
            crate::local_budget::execution_unknown(
                store,
                owner,
                attempt,
                "unconfirmed exact execution teardown",
            )?;
        }
        result
    }

    #[cfg(test)]
    pub(crate) fn test_build(
        &self,
        store: &mut CollaborationStore,
        owner: &ControllerOwner,
        execution: &ExecutionSnapshot,
        cancel: &AtomicBool,
    ) -> Result<BuildObservation, SupervisorError> {
        let generation: String = store
            .read_connection()
            .query_row("SELECT lower(hex(randomblob(32)))", [], |r| r.get(0))
            .map_err(target::TargetError::from)?;
        self.build_inner(
            store,
            owner,
            execution,
            cancel,
            generation,
            crate::execution_resources::Admission::ProfileOnly,
            None,
        )
    }
}
