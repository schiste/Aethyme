//! Ingesting a verified external event.

use super::*;

impl Broker {
    pub fn ingest_external_event(
        &mut self,
        envelope: ExternalEventEnvelope,
        received_at: i64,
    ) -> Result<ExternalEventIngestReport, ExternalEventError> {
        validate_envelope(&envelope, received_at)?;
        let expected = external_event_digest(&envelope);
        if envelope.normalized_digest != expected {
            return Err(ExternalEventError::DigestMismatch {
                expected,
                actual: envelope.normalized_digest,
            });
        }

        let local_repository = local_repository_identity(self)?;
        let pr_state = self
            .store()
            .pr_watch_state(&envelope.target_branch, envelope.pr_number)?;
        let candidates = self
            .store()
            .external_event_ownership_candidates(&envelope.commit_sha)?;
        let selected = select_owner(
            &candidates,
            pr_state
                .as_ref()
                .and_then(|state| state.last_agent_session_id),
        );
        let status = if envelope.repository != local_repository {
            ExternalEventStatus::RepositoryMismatch
        } else if envelope.occurred_at < received_at.saturating_sub(EXTERNAL_EVENT_MAX_AGE_MS) {
            ExternalEventStatus::Stale
        } else if ExternalEventKind::parse(&envelope.event_type).is_none() {
            ExternalEventStatus::UnknownEventType
        } else if pr_state.is_none() {
            ExternalEventStatus::UnknownPullRequest
        } else {
            match selected {
                OwnerSelection::One { .. } => ExternalEventStatus::PendingAdvisory,
                OwnerSelection::None => ExternalEventStatus::OwnerNotFound,
                OwnerSelection::Ambiguous => ExternalEventStatus::AmbiguousOwner,
            }
        };
        let (session_id, queue_entry_id) = match selected {
            OwnerSelection::One {
                session_id,
                queue_entry_id,
            } if status == ExternalEventStatus::PendingAdvisory => {
                (Some(session_id), queue_entry_id)
            }
            _ => (None, None),
        };
        let (mut event, deduplicated) =
            self.store()
                .record_external_event(&NewExternalEventRecord {
                    envelope,
                    status,
                    session_id,
                    queue_entry_id,
                    received_at,
                })?;
        let advisory = if event.status == ExternalEventStatus::PendingAdvisory {
            let advisory = self.complete_external_event_advisory(&event, false)?;
            event = self
                .store()
                .external_event(event.id)?
                .ok_or(BrokerError::ExternalEventNotFound(event.id))?;
            Some(advisory)
        } else {
            event
                .advisory_id
                .and_then(|id| self.store().advisory(id).ok().flatten())
        };
        if event.status == ExternalEventStatus::AdvisoryCreated {
            self.apply_review_event(
                &event.repository,
                event.pr_number,
                &event.commit_sha,
                &event.event_type,
                &event.normalized_digest,
                received_at,
            )?;
        }
        Ok(ExternalEventIngestReport {
            remediation: remediation(&event),
            event,
            deduplicated,
            ownership_candidates: candidates,
            advisory,
            non_blocking: true,
        })
    }
}
