//! Candidate-bound receipts. Only fresh submit runs can establish evidence.
//! Receipts are diagnostic history and are never loaded as authorization.
use super::{Broker, BrokerOpError, GateRunOutcome, GitRepo, VerificationCandidate};
use crate::broker::gate_trust;
use aethyme_graph_storage::knowledge::{self as store, policy};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

mod proof;
pub(super) use proof::begin;
#[cfg(test)]
mod tests;

pub(super) fn governed(
    repo: &GitRepo,
    candidate: &VerificationCandidate,
) -> Result<bool, BrokerOpError> {
    if std::env::var("AETHYME_KNOWLEDGE_K5").as_deref() != Ok("1") {
        return Ok(false);
    }
    let _span = crate::phase_telemetry::span("knowledge_candidate_scope");
    let path = ".aethyme/knowledge";
    Ok(
        repo.tree_has_path(&candidate.base, path)?
            || repo.tree_has_path(&candidate.commit, path)?,
    )
}

pub(crate) fn snapshot(repo: &GitRepo, commit: &str) -> Result<store::Snapshot, BrokerOpError> {
    let error = |reason| BrokerOpError::GraphImpactInvalid { reason };
    if !repo.tree_has_path(commit, ".aethyme/knowledge")? {
        return Ok(store::Snapshot::default());
    }
    let blob = |name: &str| -> store::Result<Vec<u8>> {
        let path = format!(".aethyme/knowledge/{name}");
        let object = repo
            .blob_at(commit, &path)
            .ok_or("missing knowledge blob")?;
        repo.graph_blob_bytes(object.trim(), 32 * 1024 * 1024)
            .map_err(|_| "unreadable knowledge blob".into())
    };
    let bytes = blob("manifest.json").map_err(error)?;
    store::from_blobs(&bytes, blob).map_err(error)
}

pub(super) fn check(
    broker: &mut Broker,
    session: i64,
    candidate: &VerificationCandidate,
    gates: &[crate::Gate],
    outcomes: &[GateRunOutcome],
    start: (i64, i64),
) -> Result<bool, BrokerOpError> {
    let _span = crate::phase_telemetry::span("knowledge_candidate_check");
    let (started, floor) = start;
    let repo = broker.repo_handle();
    let now = crate::clock::epoch_ms();
    let trusted = gate_trust::policy_at_commit(repo, &candidate.base)?;
    let explicit = matches!(
        gate_trust::assess_trusted_for_host_state(
            broker.main_root(),
            broker.storage_context().host_state_dir.as_deref(),
            &trusted,
            None
        )?,
        gate_trust::TrustDecision::Trusted
    );
    let base = snapshot(repo, &candidate.base)?;
    let tree = snapshot(repo, &candidate.commit)?;
    let inputs = serde_json::to_vec(&candidate.inputs).expect("serializable commit ids");
    let input_digest = format!("{:x}", Sha256::digest(inputs));
    let subject = format!(
        "{}:{}:{}:{}:{}",
        candidate.base, candidate.commit, candidate.tree, input_digest, trusted.policy_sha256
    );
    let mut context = policy::Context {
        subject: subject.clone(),
        now_ms: now,
        ..Default::default()
    };
    let mut seen = BTreeSet::new();
    let mut receipts = Vec::new();
    let mut valid = repo.commit_tree_id(&candidate.commit)? == candidate.tree;
    for run in outcomes {
        let Some(kind) = proof::class(&run.gate) else {
            continue;
        };
        let profile = run
            .cache_provenance
            .as_ref()
            .and_then(|p| p.execution_profile_digest.as_deref());
        let declared = gates
            .iter()
            .any(|g| g.name == run.gate && g.definition_hash == run.definition_hash);
        let fresh = if let Some(id) = run.run_id {
            id > floor
                && seen.insert(id)
                && proof::recorded(broker.store_ref(), id, session, run, profile, started, now)?
        } else {
            false
        };
        let result = proof::judge(run, &candidate.tree, explicit && declared, fresh, kind);
        if result == "pass" {
            for (id, entry) in &tree.entries {
                if let Some(record) = &entry.resource {
                    for evidence in &record.evidence {
                        if evidence.evidence_id == run.gate
                            && (candidate.inputs.contains(&evidence.implementation_revision)
                                || evidence.implementation_revision == candidate.base)
                        {
                            context.verified.insert((
                                subject.clone(),
                                id.clone(),
                                run.gate.clone(),
                                evidence.implementation_revision.clone(),
                            ));
                        }
                    }
                }
            }
        } else {
            valid = false
        }
        receipts.push(serde_json::json!({"class":kind,"run":run.run_id,"runner":run.gate,"definition":run.definition_hash,
            "profile":profile,"outcome":result,"duration_ms":run.duration_ms,"cached":run.cached}));
    }
    // Never let a candidate delete a protected knowledge manifest or
    // authorize itself. Written approvals live in this host's Git metadata,
    // outside the candidate, and only cover the exact wording shown.
    proof::written(repo, &base, &tree, &mut context)?;
    let report = policy::evaluate(&base, &tree, &context);
    let accepted = valid
        && report.passes()
        && outcomes
            .iter()
            .all(|run| run.status == crate::GateStatus::Pass);
    let event = serde_json::json!({"subject":subject,"revision":tree.revision,"base_revision":base.revision,
        "started_ms":started,"checked_ms":now,"validity":"this_submit_only","accepted":accepted,
        "evidence":if receipts.is_empty(){"absent"}else{"observed"},"receipts":receipts,
        "rules":report});
    broker.store().append_event(
        "knowledge.candidate.v1",
        Some(session),
        Some(&event.to_string()),
    )?;
    Ok(accepted)
}

impl Broker {
    /// CI uses the normal submit path and insists on the exact expected merged
    /// tree. An ordinary ready queue entry alone cannot satisfy this check.
    pub fn verify_knowledge_ci(
        &mut self,
        session: i64,
        head: &str,
        base: &str,
        tree: &str,
    ) -> Result<bool, BrokerOpError> {
        if std::env::var("AETHYME_KNOWLEDGE_K5").as_deref() != Ok("1") {
            return Ok(false);
        }
        let _span = crate::phase_telemetry::span("knowledge_ci");
        let outcome = self.submit_expecting_head(session, crate::CachePolicy::Bypass, head)?;
        Ok(outcome.entry.status == crate::MergeStatus::Verified
            && outcome.entry.base_commit == base
            && outcome.entry.head_commit == head
            && outcome.entry.merged_tree.as_deref() == Some(tree)
            && !outcome.no_changes
            && outcome.queued_batch.is_none()
            && outcome.gate_verification.status == super::SubmissionGateVerificationStatus::Passed
            && outcome.gate_verification.executed_gates > 0
            && self
                .repo_handle()
                .tree_has_path(tree, ".aethyme/knowledge/manifest.json")?)
    }
}
