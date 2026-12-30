//! What must have ended before a session is closed over its work.

use super::*;

impl Broker {
    /// The claim that keeps submissions of `session` from starting, or a
    /// refusal naming what still runs. A closed session has nothing to guard.
    pub(super) fn refuse_abandon_while_work_runs(
        &self,
        session: &Session,
    ) -> Result<Option<crate::file_lock::ExclusiveFileLock>, BrokerOpError> {
        if session.status.is_closed() {
            return Ok(None);
        }
        let refuse = |running: String| BrokerOpError::AbandonWhileWorkRuns {
            session_id: session.id,
            running,
        };
        let claim = match crate::file_lock::ExclusiveFileLock::for_submission(
            &self.main_root,
            session.id,
        ) {
            Ok(claim) => claim,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                return Err(refuse("a submission is".into()));
            }
            Err(source) => {
                return Err(BrokerOpError::OperationIo {
                    path: self.main_root.clone(),
                    source,
                });
            }
        };
        let gates = crate::gates::running_session_gates(&self.main_root, session.id);
        match gates.as_slice() {
            [] => Ok(Some(claim)),
            [gate] => Err(refuse(format!("gate {gate} is"))),
            _ => Err(refuse(format!("gates {} are", gates.join(", ")))),
        }
    }
}

#[cfg(test)]
mod tests;
