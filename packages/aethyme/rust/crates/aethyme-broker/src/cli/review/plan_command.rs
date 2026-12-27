//! `broker review plan`.

use super::*;

/// `broker review plan` -- evaluate the review policies against a change and
/// print what they would do.
///
/// A dry run with no exceptions: it reads git, reads `.aethyme/config.toml`,
/// and writes nothing. Every mutation it would make is printed as the exact
/// `aethyme broker advanced gh` command that would make it, so an operator can read the
/// decision and run it themselves before ever switching the policy on.
///
/// It deliberately does not consult the provider. Review *spend* and live
/// Chau7 tabs are the two inputs it cannot get without a network, and the plan
/// says so rather than guessing: what it shows is the decision for a pull
/// request with no reviews spent yet, which is the case an operator is trying
/// to reason about when they are writing the rules.
pub(in super::super) fn run_review_plan(parsed: Parsed) -> Result<(), UsageError> {
    let broker = open_broker(true)?;
    // Policy is repository-level and lives in the main checkout; the change
    // being planned is in whatever worktree the caller is standing in. Reading
    // both from the main root would plan the main branch against itself, which
    // is an empty diff and an answer that looks perfectly correct.
    let root = broker.main_root().to_path_buf();
    let change_root = std::env::current_dir().map_err(|error| {
        UsageError::Message(format!("cannot read the working directory: {error}"))
    })?;
    let base = parsed
        .base
        .clone()
        .unwrap_or_else(|| "aethyme/integration".to_string());
    let pull_request = parsed.pr_number.unwrap_or(0);
    // `review plan` is an offline preview and `--repo` is optional on it, but
    // the reviewer prompt it shows is the real one -- and the real one names
    // the repository in every posting command. A placeholder is the honest
    // answer: filling in a guess from the remote would print a plan that
    // differs from the prompt `review run` will actually send.
    let repository = parsed
        .repository
        .clone()
        .unwrap_or_else(|| "<owner/name>".to_string());

    let paths = git_lines(
        &change_root,
        &["diff", "--name-only", &format!("{base}...HEAD")],
    )?;
    let messages = git_output(
        &change_root,
        &["log", "--format=%B%x00", &format!("{base}..HEAD")],
    )?;
    let classification = crate::CommitClassification::merge(
        messages
            .split('\0')
            .filter(|m| !m.trim().is_empty())
            .map(crate::parse_classification),
    );

    let trigger = crate::ReviewTriggerPolicy::load(&root).map_err(to_usage)?;
    let routing = crate::ReviewRoutingPolicy::load(&root).map_err(to_usage)?;
    let reporting = crate::ReviewReportingPolicy::load(&root).map_err(to_usage)?;
    let mut projection_policy = crate::PrProjectionPolicy::load(&root).map_err(to_usage)?;
    let classification_policy = crate::ChangeClassificationPolicy::load(&root).map_err(to_usage)?;
    projection_policy.reserve_boundary_exemptions(classification_policy.boundaries.as_ref());

    // `review plan` is the offline preview: git and config, no provider call,
    // runnable while other sessions work. It therefore cannot know which
    // lifecycle transition this is, and says so in `assumptions` rather than
    // presenting a guess as a reading. `review run` derives all of this for
    // real.
    let mut facts = crate::ChangeFacts {
        trigger: Some(crate::ReviewTrigger::PullRequestOpened),
        paths: paths.clone(),
        authored_by_model: classification.model.clone(),
        classification: classification.clone(),
        from_fork: false,
        first_time_contributor: false,
        change: None,
    };
    // Offline: fork and first-time status are assumptions here, not
    // readings, so the plan reports them unknown and never shows a waiver
    // that `review run` would only write after reading them.
    let change = classify_local_change(
        &change_root,
        &root,
        &base,
        &facts,
        false,
        &classification_policy,
        // Offline: the plan assumes the pull request carries no labels.
        &[],
    )?;
    facts.change = Some(change.clone());
    let eligible = crate::eligible_types(&trigger, &facts);
    let rule_actions = crate::rule_actions(&trigger, &facts, &eligible);
    let head = git_output(&change_root, &["rev-parse", "HEAD"])?
        .trim()
        .to_string();
    let decisions = crate::schedule(
        &trigger,
        &eligible,
        &std::collections::BTreeMap::new(),
        &head,
        // Freshness invalidates a review that was already requested, and the
        // empty spend above says none was. Resolving a base here would change
        // no decision; `review run` derives it for real.
        None,
        now_ms(),
    );

    let dispatch: Vec<crate::ReviewDispatchAction> = decisions
        .iter()
        .filter_map(|decision| match decision {
            crate::ReviewTriggerDecision::Request { review_type, .. } => {
                Some(crate::dispatch_review(
                    &routing,
                    &reporting,
                    &root,
                    &repository,
                    review_type,
                    pull_request,
                    &head,
                    &[],
                    &[],
                    // A projection has no ledger to read, so it plans the
                    // first-attempt route. Consistent with the `&[]` tabs and
                    // slots above, and with the comment at the top of this
                    // function: `review run` derives all of this for real.
                    None,
                ))
            }
            _ => None,
        })
        .collect();

    let reviews: Vec<crate::ProjectedReview> = decisions
        .iter()
        .map(|decision| crate::ProjectedReview {
            review_type: decision.review_type().to_string(),
            state: match decision {
                crate::ReviewTriggerDecision::Request { .. } => {
                    crate::ProjectedReviewState::Requested
                }
                crate::ReviewTriggerDecision::Defer { .. } => crate::ProjectedReviewState::Deferred,
                crate::ReviewTriggerDecision::Skip { .. } => crate::ProjectedReviewState::Skipped,
            },
            detail: None,
        })
        .collect();
    let mut reviews = reviews;
    reviews.extend(auto_waived_reviews(&rule_actions));
    let projection = crate::ReviewProjection {
        head: Some(head.clone()),
        reviews,
        classification: classification.clone(),
        conflicts: Vec::new(),
        quality_report: None,
        change: Some(change.clone()),
        rule_labels: rule_labels(&rule_actions),
    };
    let assumed_pr = crate::PrProjectionFacts {
        pull_request,
        // Offline: the plan assumes no rule comment exists yet, as it assumes
        // no Aethyme comment and no labels (see `assumptions`).
        rule_comments: Some(std::collections::BTreeMap::new()),
        ..Default::default()
    };
    let projection_actions = crate::project(&projection_policy, &projection, &assumed_pr);
    let rule_comments = plan_rule_comments_for(
        &trigger,
        &projection_policy,
        &facts,
        true,
        &assumed_pr,
        &crate::RuleCommentContext {
            pull_request,
            head: head.clone(),
            base: base.clone(),
        },
    );

    let report = serde_json::json!({
        "policy_root": root.display().to_string(),
        "change_root": change_root.display().to_string(),
        "base": base,
        "head": head,
        "pull_request": pull_request,
        "changed_paths": paths.len(),
        "classification": classification,
        "change": change,
        "rule_actions": rule_actions,
        "trigger_enabled": trigger.enabled,
        "routing_enabled": routing.enabled,
        "projection_enabled": projection_policy.enabled,
        "eligible": eligible,
        "decisions": decisions,
        "dispatch": dispatch,
        "projection": projection_actions,
        "rule_comments": rule_comments.decisions,
        "assumptions": [
            "no reviews have been spent on this pull request yet",
            "no Chau7 tabs and no reviews are in flight",
            "the pull request carries no labels and no Aethyme comment",
            "the change is a newly opened pull request, by a known contributor, \
             not from a fork",
        ],
        "performed": false,
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| UsageError::Message(e.to_string()))?
    );
    Ok(())
}
