//! Reconciling stored events and completing their advisories.

use super::*;

impl Broker {
    pub fn reconcile_external_event(
        &mut self,
        event_id: i64,
        reconciliation: ExternalEventReconciliation,
        reason: &str,
        now: i64,
    ) -> Result<ExternalEventReconcileReport, ExternalEventError> {
        if reason.is_empty() || reason.len() > 500 {
            return Err(ExternalEventError::InvalidReconciliationReason);
        }
        let event = self
            .store()
            .external_event(event_id)?
            .ok_or(BrokerError::ExternalEventNotFound(event_id))?;
        if !event.status.is_unresolved() {
            return Err(ExternalEventError::AlreadyTerminal {
                event_id,
                status: event.status.as_str(),
            });
        }
        let reason_digest = format!("{:x}", Sha256::digest(reason.as_bytes()));
        let advisory = match reconciliation {
            ExternalEventReconciliation::Ignore => {
                self.store()
                    .ignore_external_event(event_id, &reason_digest, now)?;
                None
            }
            ExternalEventReconciliation::Assign { session_id } => {
                self.store().session(session_id)?;
                if event.status == ExternalEventStatus::RepositoryMismatch {
                    return Err(ExternalEventError::CannotAssignRepositoryMismatch { event_id });
                }
                if ExternalEventKind::parse(&event.event_type).is_none() {
                    return Err(ExternalEventError::CannotAssignUnknownType {
                        event_id,
                        event_type: event.event_type,
                    });
                }
                self.store().prepare_external_event_assignment(
                    event_id,
                    session_id,
                    &reason_digest,
                    now,
                )?;
                let pending = self
                    .store()
                    .external_event(event_id)?
                    .ok_or(BrokerError::ExternalEventNotFound(event_id))?;
                Some(self.complete_external_event_advisory(&pending, true)?)
            }
        };
        let event = self
            .store()
            .external_event(event_id)?
            .ok_or(BrokerError::ExternalEventNotFound(event_id))?;
        if event.status == ExternalEventStatus::AdvisoryCreated {
            self.apply_review_event(
                &event.repository,
                event.pr_number,
                &event.commit_sha,
                &event.event_type,
                &event.normalized_digest,
                now,
            )?;
        }
        Ok(ExternalEventReconcileReport {
            event,
            advisory,
            non_blocking: true,
        })
    }

    pub(super) fn complete_external_event_advisory(
        &mut self,
        event: &ExternalEventRecord,
        reconciled: bool,
    ) -> Result<Advisory, ExternalEventError> {
        let session_id = event
            .session_id
            .ok_or_else(|| ExternalEventError::InvalidField {
                field: "session_id",
                reason: "pending advisory has no resolved owner".into(),
            })?;
        let kind = ExternalEventKind::parse(&event.event_type).ok_or_else(|| {
            ExternalEventError::CannotAssignUnknownType {
                event_id: event.id,
                event_type: event.event_type.clone(),
            }
        })?;
        let event_id_hash = format!("{:x}", Sha256::digest(event.provider_event_id.as_bytes()));
        let mut evidence = vec![
            AdvisoryEvidence {
                kind: "external_event_type".into(),
                summary: event.event_type.clone(),
            },
            AdvisoryEvidence {
                kind: "provider_event".into(),
                summary: format!("{} event {}", event.provider.as_str(), &event_id_hash[..12]),
            },
            AdvisoryEvidence {
                kind: "pull_request".into(),
                summary: format!("PR #{} targeting {}", event.pr_number, event.target_branch),
            },
            AdvisoryEvidence {
                kind: "commit".into(),
                summary: event.commit_sha.clone(),
            },
            AdvisoryEvidence {
                kind: "verified_source".into(),
                summary: format!(
                    "{} at {}",
                    event.verification_method.as_str(),
                    event.verified_at
                ),
            },
            AdvisoryEvidence {
                kind: "safe_next_action".into(),
                summary: format!("aethyme broker advanced external-events show {}", event.id),
            },
        ];
        if reconciled {
            evidence.push(AdvisoryEvidence {
                kind: "ownership_resolution".into(),
                summary: "explicit operator assignment (reason retained as SHA-256 only)".into(),
            });
        }
        let advisory = self.persist_advisory(NewAdvisory {
            identity: format!("external:{}:{}", event.provider.as_str(), event_id_hash),
            audience: crate::AdvisoryAudience::Session,
            producer: crate::AdvisoryProducer::Coordination,
            session_id: Some(session_id),
            severity: kind.severity(),
            queue_entry_id: event.queue_entry_id,
            integration_sha: None,
            paths: Vec::new(),
            evidence,
        })?;
        self.store()
            .complete_external_event_advisory(event.id, advisory.id)?;
        self.refresh_advisory_projection()
            .map_err(|error| ExternalEventError::InvalidField {
                field: "advisory_projection",
                reason: error.to_string(),
            })?;
        Ok(advisory)
    }
}
