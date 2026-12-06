//! Repository-owned evidence required by the coordinated PR merge lane.

use std::{collections::BTreeSet, time::Duration};

use serde::Deserialize;

use crate::{
    Broker, CoordinatedCommand, GateStatus, MergeQueueEntry, MergeStatus, ResolvedGithubTarget,
    ReviewFreshness, ReviewRequest, ReviewRequestState, ReviewTriggerPolicy, ReviewVerdict,
    operations::PullRequestRefs, phase_telemetry,
};

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Policy {
    required_gates: BTreeSet<String>,
    required_reviews: BTreeSet<String>,
}

impl Policy {
    fn parse(text: &str) -> Result<Self, String> {
        let config: toml::Value = text.parse::<toml::Value>().map_err(|err| err.to_string())?;
        let Some(section) = config.get("merge_acceptance") else {
            return Ok(Self::default());
        };
        let policy: Self = section
            .clone()
            .try_into()
            .map_err(|err: toml::de::Error| err.to_string())?;
        if policy
            .required_gates
            .iter()
            .chain(&policy.required_reviews)
            .any(|name| name.trim().is_empty() || name.trim() != name)
        {
            return Err("required gate and review names must be nonempty and trimmed".into());
        }
        Ok(policy)
    }

    fn active(&self) -> bool {
        !self.required_gates.is_empty() || !self.required_reviews.is_empty()
    }
}

#[derive(Deserialize)]
struct SubmissionDetails {
    base: String,
    gates: Vec<GateEvidence>,
}

#[derive(Deserialize)]
struct GateEvidence {
    gate: String,
    tree_hash: String,
    status: GateStatus,
}

fn verify_gates(
    required: &BTreeSet<String>,
    entry: Option<&MergeQueueEntry>,
    head: &str,
    base: &str,
    tree: &str,
) -> Result<(), String> {
    let entry = entry
        .filter(|entry| {
            entry.status == MergeStatus::Verified
                && entry.head_commit == head
                && entry.merged_tree.as_deref() == Some(tree)
        })
        .ok_or("no verified submission for this session and exact candidate; run broker submit")?;
    let details: SubmissionDetails =
        serde_json::from_str(entry.details_json.as_deref().unwrap_or(""))
            .map_err(|_| "submission has no readable gate evidence; run broker submit")?;
    if details.base != base {
        return Err("submission was verified against a different base; run broker submit".into());
    }
    for name in required {
        if !details.gates.iter().any(|gate| {
            gate.gate == *name && gate.status == GateStatus::Pass && gate.tree_hash == tree
        }) {
            return Err(format!(
                "required gate {name:?} has no pass for the candidate tree"
            ));
        }
    }
    Ok(())
}

fn verify_reviews(
    required: &BTreeSet<String>,
    rows: &[ReviewRequest],
    trigger: &ReviewTriggerPolicy,
    head: &str,
    base: &str,
) -> Result<(), String> {
    for name in required {
        let require_base = trigger.schedule_for(name).freshness == ReviewFreshness::HeadAndBase;
        let latest = rows
            .iter()
            .filter(|row| {
                row.review_type == *name
                    && row.head_commit == head
                    && (!require_base || row.base_commit.as_deref() == Some(base))
            })
            .max_by_key(|row| (row.updated_at, row.id));
        if !latest.is_some_and(|row| {
            row.state == ReviewRequestState::Satisfied
                && row.completed_for_commit.as_deref() == Some(head)
                && row.verdict == Some(ReviewVerdict::Pass)
                && row.reviewer.is_some()
        }) {
            return Err(format!(
                "required review {name:?} has no passing completion for the required revision"
            ));
        }
    }
    Ok(())
}

pub(super) fn check(
    broker: &Broker,
    request: &CoordinatedCommand,
    target: &ResolvedGithubTarget,
    number: &str,
    refs: &PullRequestRefs,
) -> Result<bool, String> {
    let _phase = phase_telemetry::span("pr_merge_acceptance");
    let result = evaluate(broker, request, target, number, refs);
    phase_telemetry::add(
        match &result {
            Ok(false) => "pr_merge_acceptance_disabled",
            Ok(true) => "pr_merge_acceptance_pass",
            Err(_) => "pr_merge_acceptance_refused",
        },
        Duration::ZERO,
    );
    result.map_err(|reason| {
        format!("PR #{number} merge acceptance refused: {reason}. Nothing was run.")
    })
}

fn evaluate(
    broker: &Broker,
    request: &CoordinatedCommand,
    target: &ResolvedGithubTarget,
    number: &str,
    refs: &PullRequestRefs,
) -> Result<bool, String> {
    let repo = broker.repo_handle();
    let (policy, review_trigger) = {
        let _phase = phase_telemetry::span("pr_merge_acceptance_policy");
        let upstream = repo
            .upstream_default_checked()
            .map_err(|err| err.to_string())?;
        let source = if let Some((reference, commit)) = upstream.as_ref()
            && reference.strip_prefix("origin/") != Some(refs.base.as_str())
        {
            // A stacked PR's base branch can contain proposed policy edits.
            // Use the tracked default's committed rules on that lane.
            commit.as_str()
        } else {
            if repo.resolve_ref(&refs.base_oid).as_deref() != Some(refs.base_oid.as_str()) {
                return Err("the provider base commit is unavailable locally; sync or fetch the exact base before retrying".into());
            }
            refs.base_oid.as_str()
        };
        let Some(config) = repo
            .config_at_resolved_commit_checked(source, "config")
            .map_err(|err| err.to_string())?
        else {
            return Ok(false);
        };
        let text = config.toml_text().map_err(|err| err.to_string())?;
        let policy = Policy::parse(&text)?;
        let review_trigger = if policy.required_reviews.is_empty() {
            ReviewTriggerPolicy::default()
        } else {
            ReviewTriggerPolicy::from_toml_str(&text, ".aethyme/config")
                .map_err(|err| err.to_string())?
        };
        (policy, review_trigger)
    };
    if !policy.active() {
        return Ok(false);
    }
    if request.args.iter().any(|arg| arg == "--rebase") && !policy.required_gates.is_empty() {
        return Err("submission gates verify a merged tree; use --squash or --merge".into());
    }
    if !policy.required_gates.is_empty() {
        let _phase = phase_telemetry::span("pr_merge_acceptance_gates");
        let entry = broker
            .store_ref()
            .latest_merge_queue_for_session_and_head(request.session_id, &refs.head_oid)
            .map_err(|err| err.to_string())?
            .into_iter()
            .rev()
            .find(|row| row.head_commit == refs.head_oid);
        let simulation = repo
            .merge_tree_simulate(&refs.base_oid, &refs.head_oid)
            .map_err(|err| err.to_string())?;
        if !simulation.conflicts.is_empty() {
            return Err("the current merge candidate conflicts".into());
        }
        verify_gates(
            &policy.required_gates,
            entry.as_ref(),
            &refs.head_oid,
            &refs.base_oid,
            &simulation.tree,
        )?;
    }
    if !policy.required_reviews.is_empty() {
        let _phase = phase_telemetry::span("pr_merge_acceptance_reviews");
        if policy
            .required_reviews
            .iter()
            .any(|name| review_trigger.schedule_for(name).freshness == ReviewFreshness::HeadAndBase)
        {
            let _ancestry = phase_telemetry::span("pr_merge_acceptance_review_ancestry");
            // Completion attests the checkout's head; the base on the ledger
            // was observed at request time. Require the reviewed head to
            // include that base so the two facts describe the same candidate.
            if !repo
                .is_ancestor_checked(&refs.base_oid, &refs.head_oid)
                .map_err(|err| err.to_string())?
            {
                return Err("required head_and_base review needs a head that includes the live base; update the PR branch and review the new head".into());
            }
        }
        let pr = number
            .parse::<i64>()
            .map_err(|_| "invalid pull request number")?;
        let rows = broker
            .store_ref()
            .review_requests_for_pr(&target.display_slug, pr)
            .map_err(|err| err.to_string())?;
        verify_reviews(
            &policy.required_reviews,
            &rows,
            &review_trigger,
            &refs.head_oid,
            &refs.base_oid,
        )?;
    }
    Ok(true)
}
