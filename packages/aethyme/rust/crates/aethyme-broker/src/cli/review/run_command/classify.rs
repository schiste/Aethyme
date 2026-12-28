//! What kind of change this is, and which reviews and rule actions follow.

use super::*;

/// What the classification reads, all of it already in hand.
pub(super) struct Inputs<'a> {
    pub(super) root: &'a Path,
    pub(super) change_root: &'a Path,
    pub(super) base: &'a str,
    pub(super) head: &'a str,
    pub(super) classification: &'a crate::CommitClassification,
    pub(super) previous: Option<&'a crate::PullRequestObservation>,
    pub(super) labels: &'a [String],
}

pub(super) struct Classified {
    pub(super) facts: crate::ChangeFacts,
    pub(super) snapshot: Option<crate::ProviderPullRequest>,
    pub(super) change: crate::ChangeClassification,
    pub(super) eligible: Vec<crate::EligibleReview>,
    pub(super) rule_actions: crate::RuleActions,
}

pub(super) fn classify_change(
    inputs: Inputs<'_>,
    paths: Vec<String>,
    provider_change: Option<ProviderChange>,
    snapshot_read: std::thread::JoinHandle<Option<crate::ProviderPullRequest>>,
    policies: &Policies,
) -> Result<Classified, UsageError> {
    let Inputs {
        root,
        change_root,
        base,
        head,
        classification,
        previous,
        labels,
    } = inputs;
    let (mut facts, snapshot) = gather_change_facts(
        root,
        joined(snapshot_read).flatten(),
        paths,
        // Git lists the whole change; the provider may not.
        provider_change
            .as_ref()
            .is_none_or(|change| change.files_complete),
        classification.clone(),
        previous,
    );
    let classify = crate::phase_telemetry::span("review_run_classify");
    let change = match provider_change {
        Some(change) => {
            classify_provider_change(root, change, &facts, &policies.classification, labels)
        }
        None => classify_local_change(
            change_root,
            root,
            base,
            head,
            &facts,
            &policies.classification,
            labels,
        )?,
    };
    drop(classify);
    facts.change = Some(change.clone());
    let eligible = crate::eligible_types(&policies.trigger, &facts);
    let rule_actions = crate::rule_actions(&policies.trigger, &facts, &eligible);
    Ok(Classified {
        facts,
        snapshot,
        change,
        eligible,
        rule_actions,
    })
}
