//! One tick of the review router for one pull request.

use super::*;

/// Perform one tick of the review router for one pull request.
///
/// This is `review plan` with the assumptions replaced by facts -- the ledger
/// for what has been spent, a Chau7 snapshot for what is in flight, and a
/// read-only `gh` for what the pull request already says -- followed by the
/// effects. `--dry-run` stops after the plan, which is what makes the first
/// run against a real repository safe to look at.
pub(in super::super) fn run_review_run(parsed: Parsed) -> Result<serde_json::Value, UsageError> {
    // A dry run performs nothing, so it needs neither a session nor a write
    // lock -- which is what makes it runnable while other sessions are working.
    let session_id = match parsed.session {
        Some(id) => Some(id),
        None if parsed.dry_run => None,
        None => {
            return Err(UsageError::Message(
                "review run requires --session <id>".into(),
            ));
        }
    };
    let repository = parsed
        .repository
        .clone()
        .ok_or_else(|| UsageError::Message("review run requires --repo <owner/name>".into()))?;
    let pull_request = parsed
        .pr_number
        .ok_or_else(|| UsageError::Message("review run requires --pr <number>".into()))?;

    let mut broker = open_broker(parsed.dry_run)?;
    let root = broker.main_root().to_path_buf();
    let change_root = std::env::current_dir().map_err(|error| {
        UsageError::Message(format!("cannot read the working directory: {error}"))
    })?;
    let base = parsed
        .base
        .clone()
        .unwrap_or_else(|| "aethyme/integration".to_string());

    let trigger = crate::ReviewTriggerPolicy::load(&root).map_err(to_usage)?;
    let routing = crate::ReviewRoutingPolicy::load(&root).map_err(to_usage)?;
    let reporting = crate::ReviewReportingPolicy::load(&root).map_err(to_usage)?;
    let mut projection_policy = crate::PrProjectionPolicy::load(&root).map_err(to_usage)?;
    let classification_policy = crate::ChangeClassificationPolicy::load(&root).map_err(to_usage)?;
    projection_policy.reserve_boundary_exemptions(classification_policy.boundaries.as_ref());

    // The provider reads none of the steps below depend on, started now so
    // their latency overlaps the change read and the ledger work. Each is
    // joined where the run used to make it.
    let ProviderPrefetch {
        snapshot: snapshot_read,
        pr_facts: pr_facts_read,
    } = ProviderPrefetch::start(&root, &change_root, &repository, pull_request);

    // Where the change is read from. The working directory is right for an
    // agent routing its own branch and impossible for a sweep, which visits
    // every open pull request and is standing in none of them; the git reads
    // below would fail on the first one. So the source is chosen before either
    // is attempted, never after.
    let change_read = crate::phase_telemetry::span("review_run_change_read");
    let (paths, classification, head, provider_change) = if parsed.from_provider {
        let change =
            read_change_from_provider(&root, &repository, pull_request).ok_or_else(|| {
                UsageError::Message(format!(
                    "cannot read pull request {pull_request} from {repository}; \
                 --from-provider needs an authenticated gh. Nothing was reviewed or \
                 waived; run it again"
                ))
            })?;
        (
            change.paths.clone(),
            change.classification.clone(),
            change.head.clone(),
            Some(change),
        )
    } else {
        let LocalChange {
            head,
            paths,
            classification,
        } = read_local_change(&change_root, &base)?;
        (paths, classification, head, None)
    };
    drop(change_read);

    // Push-triggered runs must never classify a later head as the pushed one.
    // This check also happens before expiring or creating any ledger rows.
    if let Some(expected) = parsed.head.as_deref()
        && expected != head
    {
        return Err(UsageError::Message(format!(
            "pull request {pull_request} is at {head}, not the expected head {expected}; review was not run"
        )));
    }

    // Before reading anything, stop waiting on reviews nobody is coming back
    // for. This has to happen first: an expired row becomes `abandoned`, which
    // is neither spend nor in flight, so a tick that read either before
    // expiring would plan against a repository whose slots are still held by
    // reviewers that died days ago.
    let open = broker
        .store()
        .review_requests_in_flight(&repository)
        .map_err(to_usage)?;
    let expired = crate::expired(&routing, &open, now_ms());
    if !parsed.dry_run {
        for review in &expired {
            broker
                .store()
                .set_review_request_state(
                    review.id,
                    crate::ReviewRequestState::Abandoned,
                    Some(&review.why),
                    now_ms(),
                )
                .map_err(to_usage)?;
        }
    }
    let expired_ids: std::collections::BTreeSet<i64> =
        expired.iter().map(|review| review.id).collect();

    // The three facts `review plan` has to assume. Spend is this pull request's
    // history; concurrency is the whole repository's, because `max_concurrent`
    // is a per-repository budget. Reading the slot count from this pull
    // request's rows would quietly multiply the cap by the number of open pull
    // requests, which is the opposite of what a cap is for.
    let recorded = broker
        .store()
        .review_requests_for_pr(&repository, pull_request)
        .map_err(to_usage)?;
    let spend = crate::spend_by_type(
        &recorded
            .iter()
            .filter(|row| !expired_ids.contains(&row.id))
            .cloned()
            .collect::<Vec<_>>(),
    );
    // A dry run performs nothing, so the rows it just decided to expire are
    // still open in the database. Dropping them here is what makes the plan it
    // prints the plan a real run would follow.
    let still_open: Vec<crate::ReviewRequest> = open
        .into_iter()
        .filter(|row| !expired_ids.contains(&row.id))
        .collect();
    let in_flight = crate::in_flight(&still_open);
    let tabs = read_tab_snapshot(&parsed)?;

    // Reviewer workspaces nobody is using any more. Every row this pull
    // request ever had, with this tick's expiries applied so a dry run plans
    // what a real run would do, and the tab list as the other half: a
    // dimension whose rows have all settled but whose tab is still standing in
    // the workspace is a reviewer that finished and was never released.
    //
    // Derived here rather than inside `dispatch_review` because it is not a
    // per-requested-review decision. A dimension can need reclaiming on a tick
    // that requests nothing at all -- which is the common case, since the
    // reviewer usually posts long after the push that asked for it.
    let reconciled: Vec<crate::ReviewRequest> = recorded
        .iter()
        .cloned()
        .map(|mut row| {
            if expired_ids.contains(&row.id) {
                row.state = crate::ReviewRequestState::Abandoned;
            }
            row
        })
        .collect();
    let teardown = crate::finished_workspaces(&routing, &root, pull_request, &reconciled, &tabs);
    let pr_facts = joined(pr_facts_read).unwrap_or_else(|| {
        Err(UsageError::Message(format!(
            "reading the facts of pull request {pull_request} from {repository} failed"
        )))
    })?;

    let previous = broker
        .store()
        .pull_request_observation(&repository, pull_request)
        .map_err(to_usage)?;
    let (mut facts, snapshot) = gather_change_facts(
        &root,
        joined(snapshot_read).flatten(),
        paths,
        // Git lists the whole change; the provider may not.
        provider_change
            .as_ref()
            .is_none_or(|change| change.files_complete),
        classification.clone(),
        previous.as_ref(),
    );
    let classify = crate::phase_telemetry::span("review_run_classify");
    let change = match provider_change {
        Some(change) => classify_provider_change(
            &root,
            change,
            &facts,
            &classification_policy,
            &pr_facts.current_labels,
        ),
        None => classify_local_change(
            &change_root,
            &root,
            &base,
            &head,
            &facts,
            &classification_policy,
            &pr_facts.current_labels,
        )?,
    };
    drop(classify);
    facts.change = Some(change.clone());
    let eligible = crate::eligible_types(&trigger, &facts);
    let mut rule_actions = crate::rule_actions(&trigger, &facts, &eligible);
    // A waiver binds to the head that was classified, and holds only if the
    // file list and the diff described that head. Both were read after it, so
    // the same head now, before anything shows or writes the waiver, proves
    // it: a push in between must not carry an excuse onto code nobody
    // measured. Unreadable counts as moved.
    if !rule_actions.waivers.is_empty() && !parsed.dry_run {
        let current = if parsed.from_provider {
            read_pull_request_head(&root, &repository, pull_request)
        } else {
            git_output(&change_root, &["rev-parse", "HEAD"])
                .ok()
                .map(|head| head.trim().to_string())
        };
        if current.as_deref() != Some(head.as_str()) {
            eprintln!(
                "Warning: {repository}#{pull_request} is no longer at {} after it was \
                 classified; no automatic waiver was written. The next run classifies the new head.",
                short_sha(&head)
            );
            refuse_waivers(
                &mut rule_actions,
                "the head moved while the change was being read",
            );
        }
    }
    // A provider-driven run must never present a local tracking ref as the
    // current target of the PR, nor use a snapshot of a different head.
    // A local run without a provider observation
    // can still schedule against the base it actually used to read the change.
    let base_commit = match &snapshot {
        Some(snapshot) if snapshot.head_commit == head => snapshot.base_commit.clone(),
        None if !parsed.from_provider => git_output(&change_root, &["rev-parse", &base])
            .ok()
            .map(|oid| oid.trim().to_string())
            .filter(|oid| !oid.is_empty()),
        _ => None,
    };
    if base_commit.is_none() {
        crate::phase_telemetry::add("review_run_base_unproven", std::time::Duration::ZERO);
    }
    let decisions = crate::schedule(
        &trigger,
        &eligible,
        &spend,
        &head,
        base_commit.as_deref(),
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
                    &tabs,
                    &in_flight,
                    // From `reconciled` rather than `recorded`: this tick's
                    // expiries are already applied there, so a review the
                    // router just gave up on is read as the abandoned row it
                    // has become.
                    crate::last_refusal(&reconciled, review_type),
                ))
            }
            _ => None,
        })
        .collect();

    let reviews: Vec<crate::ProjectedReview> = decisions
        .iter()
        .map(|decision| {
            // A waived dimension settles, so `schedule` reports it exactly as
            // it reports one already reviewed: `Skip`. Rendering that as
            // "skipped" would put a waiver and a completed review under the
            // same word on the pull request, which is the confusion #172 is
            // about. The ledger is consulted only for the `Skip` case and only
            // at this head, so nothing else can be relabelled by a waiver.
            let waiver = match decision {
                crate::ReviewTriggerDecision::Skip { .. } => {
                    crate::waiver_for(&reconciled, decision.review_type(), &head)
                }
                _ => None,
            };
            crate::ProjectedReview {
                review_type: decision.review_type().to_string(),
                state: match decision {
                    crate::ReviewTriggerDecision::Request { .. } => {
                        crate::ProjectedReviewState::Requested
                    }
                    crate::ReviewTriggerDecision::Defer { .. } => {
                        crate::ProjectedReviewState::Deferred
                    }
                    crate::ReviewTriggerDecision::Skip { .. } if waiver.is_some() => {
                        crate::ProjectedReviewState::Waived
                    }
                    crate::ReviewTriggerDecision::Skip { .. } => {
                        crate::ProjectedReviewState::Skipped
                    }
                },
                detail: waiver.map(|waiver| format!("{}: {}", waiver.who, waiver.reason)),
            }
        })
        .collect();
    let mut reviews = reviews;
    reviews.extend(auto_waived_reviews(&rule_actions));
    let projection_actions = crate::project(
        &projection_policy,
        &crate::ReviewProjection {
            head: Some(head.clone()),
            reviews,
            classification: classification.clone(),
            conflicts: Vec::new(),
            quality_report: None,
            change: Some(change.clone()),
            rule_labels: rule_labels(
                &rule_actions,
                &projection_policy.label_prefix,
                &pr_facts.current_labels,
            ),
        },
        &pr_facts,
    );

    let mut plan = crate::plan_execution(
        &dispatch,
        &projection_actions,
        &teardown,
        pull_request,
        &repository,
    );
    let rule_comments = plan_rule_comments_for(
        &trigger,
        &projection_policy,
        &facts,
        &pr_facts,
        &crate::RuleCommentContext {
            pull_request,
            head: head.clone(),
            base: snapshot
                .as_ref()
                .map(|snapshot| snapshot.base_ref.clone())
                .filter(|base_ref| !base_ref.is_empty())
                .unwrap_or_else(|| base.clone()),
        },
    );
    // After the projection, so the review record is current before a rule's
    // comment points at it.
    for action in &rule_comments.actions {
        plan.gh.push(crate::GhCall {
            review_type: None,
            purpose: action.reason(pull_request),
            args: action.gh_args(&repository, pull_request),
            destructive: matches!(action, crate::RuleCommentAction::Delete { .. }),
        });
    }
    let with_rule_comments = |mut report: serde_json::Value| {
        report["rule_comments"] = serde_json::json!(rule_comments.decisions);
        report
    };

    if parsed.dry_run {
        return Ok(with_rule_comments(build_review_run_report(
            &base,
            &head,
            pull_request,
            &plan,
            &[],
            &[],
            &expired,
            facts.trigger,
            false,
        )));
    }

    // Automatic waivers (#584) are recorded through the same ledger write as
    // `review waive`, bound to this head, before anything is projected that
    // shows them. One already written at this head is left alone, and a
    // satisfied review is never replaced by an excuse.
    for planned in &rule_actions.waivers {
        if crate::waiver_for(&reconciled, &planned.review_type, &head).is_some() {
            continue;
        }
        if let Some(existing) = broker
            .store()
            .latest_review_request(&repository, pull_request, &planned.review_type, Some(&head))
            .map_err(to_usage)?
            && existing.state == crate::ReviewRequestState::Satisfied
        {
            continue;
        }
        let waiver = crate::ReviewWaiver::new(Some(&auto_waiver_author(planned)), &planned.reason);
        broker
            .store()
            .waive_review_request(
                &repository,
                pull_request,
                &planned.review_type,
                &head,
                &waiver.detail(),
                now_ms(),
            )
            .map_err(to_usage)?;
    }

    // Record before performing. See `review_execution`'s module comment: a
    // crash after this point costs a missed review, and a crash before it would
    // cost a duplicated one.
    let mut recorded_now = Vec::new();
    let mut skipped = Vec::new();
    // Which row answers for which dimension, so a `gh` call that fails can
    // reopen exactly the review it failed to ask for.
    let mut rows_by_type: std::collections::BTreeMap<String, i64> =
        std::collections::BTreeMap::new();
    for write in &plan.ledger {
        let (request, created) = broker
            .store()
            .record_review_request_with_trigger(
                &repository,
                pull_request,
                &write.review_type,
                &head,
                base_commit.as_deref(),
                write.backend,
                facts.trigger,
                now_ms(),
            )
            .map_err(to_usage)?;
        if !created {
            skipped.push(serde_json::json!({
                "review_type": write.review_type,
                "why": "already recorded for this head",
                "state": request.state,
            }));
            continue;
        }
        if write.state != crate::ReviewRequestState::Requested {
            broker
                .store()
                .set_review_request_state(
                    request.id,
                    write.state,
                    write.detail.as_deref(),
                    now_ms(),
                )
                .map_err(to_usage)?;
        }
        rows_by_type.insert(write.review_type.clone(), request.id);
        recorded_now.push(write.review_type.clone());
    }

    // Every GitHub write goes through the coordinated lane, which takes the
    // repository write lock and records the operation. A failed call stops the
    // tick: the rest of the projection describes a pull request state this one
    // was supposed to establish.
    //
    // Before it stops, the review that call was asking for goes back to
    // `abandoned`. The ledger's unique index makes a row permanent for its
    // head, so leaving it at `requested` would mean one failed `gh` call
    // settles that dimension forever -- the next tick would read the row,
    // count it as spend, and skip. `abandoned` is the one state the router may
    // ask about again, which is what turns a transient GitHub failure into a
    // retry instead of a silently missing review.
    let mut performed = Vec::new();
    let _github_writes = crate::phase_telemetry::span("review_run_github_writes");
    for call in &plan.gh {
        let report = broker
            .run_coordinated_operation(crate::CoordinatedCommand {
                session_id: session_id.expect("a non-dry run requires a session"),
                provider: crate::OperationProvider::Github,
                repository: Some(repository.clone()),
                resolved_target: None,
                scope: Some(format!("pr/{pull_request}")),
                declared_effect: Some(if call.destructive {
                    crate::OperationEffect::Destructive
                } else {
                    crate::OperationEffect::Write
                }),
                destructive_confirmed: call.destructive,
                cross_session: None,
                ref_write_acknowledged: false,
                authorization_reason: Some(call.purpose.clone()),
                args: call.args.clone(),
            })
            .map_err(to_usage)?;
        // What the provider said, classified. Built for every call because the
        // failing branch below needs it in two places and the report needs it
        // whether or not a review row is attached to this call.
        let refusal = if report.stdout_truncated || report.stderr_truncated {
            crate::ReviewRefusal::from_provider_output(
                "",
                "",
                "provider output was truncated; refusal evidence is incomplete",
            )
        } else {
            crate::ReviewRefusal::from_provider_output(
                &report.stdout,
                &report.stderr,
                &format!("the coordinated GitHub write failed: {}", call.purpose),
            )
        };
        performed.push(serde_json::json!({
            "purpose": call.purpose,
            "operation_id": report.operation.id,
            "success": report.command_success,
            // Why it failed, in the provider's own words and as a class. #173:
            // this was dropped, so a spent quota reached the operator as a row
            // indistinguishable from "not requested yet".
            "refusal": (!report.command_success).then(|| refusal.clone()),
        }));
        if !report.command_success {
            if let Some(id) = call
                .review_type
                .as_deref()
                .and_then(|review_type| rows_by_type.get(review_type))
            {
                broker
                    .store()
                    .set_review_request_state(
                        *id,
                        crate::ReviewRequestState::Abandoned,
                        // The classification and the provider's words, not the
                        // fact that something failed -- which the state
                        // already said. `abandoned` is where a refused review
                        // lands, and until now the row could not say whether
                        // waiting would help (#173).
                        Some(&refusal.detail()),
                        now_ms(),
                    )
                    .map_err(to_usage)?;
            }
            // The report still goes out: it names the operation that failed
            // and the row that went back to `abandoned`, which is what a
            // caller needs to decide whether to retry.
            print_json(&with_rule_comments(build_review_run_report(
                &base,
                &head,
                pull_request,
                &plan,
                &performed,
                &skipped,
                &expired,
                facts.trigger,
                true,
            )))?;
            // The classification rides on the error too. A caller that only
            // reads exit status and stderr is the common case, and it is the
            // one that spent 48 hours not knowing in #173.
            return Err(UsageError::Message(format!(
                "coordinated GitHub write failed: {} [{}]",
                call.purpose,
                refusal.detail()
            )));
        }
    }

    // The tick acted, so this look becomes the one the next tick compares
    // against. Deliberately last: recording it earlier would mean a tick that
    // failed part-way had already declared the transition handled, and the
    // next tick would see `Scheduled` and never retry what it missed. A tick
    // that postponed something for want of the provenance has not handled the
    // transition either.
    if let Some(snapshot) = snapshot.as_ref().filter(|snapshot| {
        !waits_for_provenance(snapshot, &eligible, &rule_actions, &rule_comments)
    }) {
        broker
            .store()
            .record_pull_request_observation(&crate::PullRequestObservation {
                repository: repository.clone(),
                pr_number: pull_request,
                head_commit: snapshot.head_commit.clone(),
                base_ref: snapshot.base_ref.clone(),
                base_commit: snapshot.base_commit.clone(),
                is_draft: snapshot.is_draft,
                state: snapshot.state.clone(),
                dismissed_reviews: snapshot.dismissed_reviews,
                observed_at: now_ms(),
            })
            .map_err(to_usage)?;
    }

    Ok(with_rule_comments(build_review_run_report(
        &base,
        &head,
        pull_request,
        &plan,
        &performed,
        &skipped,
        &expired,
        facts.trigger,
        true,
    )))
}
