use super::*;
use crate::{BrokerOpError, MergeQueueEntry, MergeStatus};
use std::collections::BTreeMap;

mod inventory;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Closure {
    pub queue_id: Option<i64>,
    pub head: String,
    pub candidate: Option<String>,
    pub findings: BTreeMap<String, Finding>,
    pub rationale: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    pub revision: String,
    pub source: String,
    pub source_revision: String,
    pub categories: Vec<String>,
    pub consolidated: bool,
}

fn blocked(reason: impl std::fmt::Display) -> BrokerOpError {
    BrokerOpError::ReviewLifecycle {
        reason: format!("initiative closure: {reason}"),
    }
}

impl Broker {
    pub(crate) fn stage_distillation(
        &self,
        entry: &MergeQueueEntry,
        base: &str,
        candidate: &str,
        passed: bool,
    ) -> Result<(), BrokerOpError> {
        let Some(old) = self
            .initiative(entry.session_id, Visibility::Private)
            .map_err(blocked)?
        else {
            return Ok(());
        };
        let _span = crate::phase_telemetry::span("initiative_stage");
        if !passed
            || !matches!(
                old.status,
                Status::Active | Status::Closing | Status::Distilled
            )
        {
            return Err(blocked("needs fresh gates and an open initiative"));
        }
        let repo = self.repo_handle();
        let before = crate::merge::knowledge::snapshot(repo, base)?;
        let after = crate::merge::knowledge::snapshot(repo, candidate)?;
        let findings = inventory::collect(&before, &after, &old)?;
        let mut next = old.clone();
        next.status = Status::Closing;
        next.closure = Some(Closure {
            queue_id: Some(entry.id),
            head: entry.head_commit.clone(),
            candidate: Some(candidate.to_owned()),
            findings,
            rationale: None,
        });
        if next != old {
            next.revision = old
                .revision
                .checked_add(1)
                .ok_or_else(|| blocked("revision overflow"))?;
            self.persist_initiative(Some(&old), &next)
                .map_err(blocked)?;
        }
        Ok(())
    }

    /// Supply a negative result for an abandoned spike, or a justification
    /// if a successful submit had no lasting knowledge changes.
    pub fn distill_initiative(
        &self,
        session: i64,
        expected: u64,
        abandon: bool,
        rationale: Option<String>,
        policy: &Access,
    ) -> Result<Initiative, BrokerOpError> {
        let _span = crate::phase_telemetry::span("initiative_distill");
        let old = self
            .initiative(session, policy.clearance)
            .map_err(blocked)?
            .ok_or_else(|| blocked("unregistered"))?;
        let branch = self.store_ref().session(session)?;
        let head = self
            .repo_handle()
            .resolve_ref(&format!("refs/heads/{}", branch.branch))
            .ok_or_else(|| blocked("missing head"))?;
        let next = inventory::complete(&old, expected, abandon, head, rationale)?;
        if next == old {
            return Ok(old);
        }
        for item in &old.artifacts {
            if item.retention != Retention::Transient {
                self.read_media(session, &item.sha256, policy)
                    .map_err(blocked)?;
            }
        }
        self.persist_initiative(Some(&old), &next)
            .map_err(blocked)?;
        Ok(next)
    }

    pub(crate) fn require_distillation(
        &self,
        session: i64,
        abandon: bool,
    ) -> Result<(), BrokerOpError> {
        let Some(item) = self
            .initiative(session, Visibility::Private)
            .map_err(blocked)?
        else {
            return Ok(());
        };
        let _span = crate::phase_telemetry::span("initiative_finish");
        let owner = self.store_ref().session(session)?;
        if owner.status.is_closed() {
            return Ok(());
        }
        let proof = item
            .closure
            .filter(|_| item.status == Status::Distilled)
            .ok_or_else(|| blocked("missing distillation"))?;
        if self
            .repo_handle()
            .resolve_ref(&format!("refs/heads/{}", owner.branch))
            .as_ref()
            != Some(&proof.head)
        {
            return Err(blocked("stale head"));
        }
        if let Some(id) = proof.queue_id {
            let latest = self.store_ref().latest_merge_queue_for_session(session)?;
            if !latest.is_some_and(|row| {
                row.id == id
                    && row.head_commit == proof.head
                    && matches!(
                        row.status,
                        MergeStatus::Verified
                            | MergeStatus::Promoted
                            | MergeStatus::ExternallyLanded
                    )
            }) {
                return Err(blocked("resubmit and distill the latest candidate"));
            }
        } else if !abandon || proof.rationale.is_none() {
            return Err(blocked("abandon only"));
        }
        Ok(())
    }
}
#[cfg(test)]
pub(super) mod tests;
