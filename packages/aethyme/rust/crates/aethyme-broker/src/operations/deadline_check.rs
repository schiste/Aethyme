//! Checking an admission deadline.

use super::*;

impl AdmissionDeadline {
    /// Refuse before starting a stage whose budget is already gone. `stage`
    /// completes "while ...", so it reads as the thing that was being done.
    pub(super) fn check(&self, repository: &str, stage: &str) -> Result<(), BrokerOpError> {
        if self.expired() {
            return Err(BrokerOpError::AdmissionTimedOut {
                repository: repository.into(),
                stage: stage.into(),
                budget: self.budget_label(),
            });
        }
        Ok(())
    }

    /// What the lock may still wait for, after preparation took its share.
    ///
    /// A caller who asked to refuse still refuses; a caller who asked to wait
    /// forever still waits. Only a bounded request is narrowed.
    pub(super) fn remaining_queue_wait(&self, queue_wait: QueueWait) -> QueueWait {
        match queue_wait {
            QueueWait::Forever | QueueWait::Refuse => queue_wait,
            QueueWait::Seconds(_) => match self.remaining() {
                // Zero would read as "wait none" and silently become a refusal
                // with the wrong error; the caller checks expiry before this.
                Some(left) => QueueWait::Seconds(left.as_secs().max(1)),
                None => queue_wait,
            },
        }
    }
}
