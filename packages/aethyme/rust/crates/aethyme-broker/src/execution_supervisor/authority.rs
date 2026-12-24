//! Requiring an active producer and building.

use super::*;

pub(super) fn active(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    execution: &ExecutionSnapshot,
) -> Result<crate::local_authority::Guard, SupervisorError> {
    let guard = target::authorize(store, owner)?;
    require_active(store, owner, execution, &guard)?;
    Ok(guard)
}

pub(super) fn require_active(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    execution: &ExecutionSnapshot,
    _authority: &crate::local_authority::Guard,
) -> Result<(), SupervisorError> {
    let status = target::status(store, owner.target())?;
    if status.revision.as_ref() != Some(execution.target_revision())
        || status.phase != target::Phase::Verifying
    {
        return Err(SupervisorError::Cancelled);
    }
    Ok(())
}

impl DockerExecutor {
    /// Execute once under a current finite budget attempt and host admission.
    pub fn build(
        &self,
        store: &mut CollaborationStore,
        owner: &ControllerOwner,
        execution: &ExecutionSnapshot,
        attempt: &crate::local_budget::Attempt,
        cancel: &AtomicBool,
    ) -> Result<BuildObservation, SupervisorError> {
        self.build_with_pre_finish_observer(store, owner, execution, attempt, cancel, |_, _| {})
    }

    #[cfg(test)]
    pub(crate) fn test_build_with_pre_finish_observer(
        &self,
        store: &mut CollaborationStore,
        owner: &ControllerOwner,
        execution: &ExecutionSnapshot,
        attempt: &crate::local_budget::Attempt,
        cancel: &AtomicBool,
        witness: std::sync::mpsc::SyncSender<BuildObservationWitness>,
    ) -> Result<BuildObservation, SupervisorError> {
        self.build_with_pre_finish_observer(
            store,
            owner,
            execution,
            attempt,
            cancel,
            move |result, run_id| {
                witness
                    .send(BuildObservationWitness::capture(result, run_id))
                    .unwrap_or(());
            },
        )
    }
}
