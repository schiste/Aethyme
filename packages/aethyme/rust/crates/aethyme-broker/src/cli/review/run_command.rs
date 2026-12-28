//! One tick of the review router for one pull request.

use super::*;

mod change;
mod classify;
mod comments;
mod dispatch;
mod github;
mod heads;
mod ledger_writes;
mod projected;
mod request;
mod slots;

use request::Policies;

/// The pull request and head one tick acts on.
struct Target<'a> {
    root: &'a Path,
    repository: &'a str,
    pull_request: i64,
    head: &'a str,
}

/// Perform one tick of the review router for one pull request.
///
/// This is `review plan` with the assumptions replaced by facts -- the ledger
/// for what has been spent, a Chau7 snapshot for what is in flight, and a
/// read-only `gh` for what the pull request already says -- followed by the
/// effects. `--dry-run` stops after the plan, which is what makes the first
/// run against a real repository safe to look at.
pub(in super::super) fn run_review_run(parsed: Parsed) -> Result<serde_json::Value, UsageError> {
    let (session_id, repository, pull_request) = request::check_request(&parsed)?;

    let mut broker = open_broker(parsed.dry_run)?;
    let root = broker.main_root().to_path_buf();
    let change_root = std::env::current_dir().map_err(|error| {
        UsageError::Message(format!("cannot read the working directory: {error}"))
    })?;
    let base = parsed
        .base
        .clone()
        .unwrap_or_else(|| "aethyme/integration".to_string());

    let policies = request::load_policies(&root)?;

    // The provider reads none of the steps below depend on, started now so
    // their latency overlaps the change read and the ledger work. Each is
    // joined where the run used to make it.
    let ProviderPrefetch {
        snapshot: snapshot_read,
        pr_facts: pr_facts_read,
    } = ProviderPrefetch::start(&root, &change_root, &repository, pull_request);

    let change::ChangeRead {
        paths,
        classification,
        head,
        provider_change,
    } = change::read_change(
        &parsed,
        (&root, &change_root),
        &base,
        &repository,
        pull_request,
    )?;
    change::check_expected_head(&parsed, &head, pull_request)?;

    let target = Target {
        root: &root,
        repository: &repository,
        pull_request,
        head: &head,
    };
    let slots = slots::expire_and_count(
        &mut broker,
        &policies.routing,
        parsed.dry_run,
        &repository,
        pull_request,
    )?;
    let tabs = read_tab_snapshot(&parsed)?;

    let reconciled = slots.reconciled();
    let teardown =
        crate::finished_workspaces(&policies.routing, &root, pull_request, &reconciled, &tabs);
    let pr_facts = joined(pr_facts_read).unwrap_or_else(|| {
        Err(UsageError::Message(format!(
            "reading the facts of pull request {pull_request} from {repository} failed"
        )))
    })?;

    let previous = broker
        .store()
        .pull_request_observation(&repository, pull_request)
        .map_err(to_usage)?;
    let classify::Classified {
        facts,
        snapshot,
        change,
        eligible,
        mut rule_actions,
    } = classify::classify_change(
        classify::Inputs {
            root: &root,
            change_root: &change_root,
            base: &base,
            head: &head,
            classification: &classification,
            previous: previous.as_ref(),
            labels: &pr_facts.current_labels,
        },
        paths,
        provider_change,
        snapshot_read,
        &policies,
    )?;
    heads::hold_waivers_to_head(
        &parsed,
        (&root, &change_root),
        &repository,
        pull_request,
        &head,
        &mut rule_actions,
    );
    let base_commit =
        heads::base_commit_for(&parsed, snapshot.as_ref(), &head, &change_root, &base);
    let decisions = crate::schedule(
        &policies.trigger,
        &eligible,
        &slots.spend,
        &head,
        base_commit.as_deref(),
        now_ms(),
    );
    let dispatch = dispatch::dispatch_requests(
        &policies,
        &target,
        &decisions,
        &tabs,
        &slots.in_flight,
        &reconciled,
    );

    let reviews = projected::projected_reviews(&decisions, &reconciled, &head, &rule_actions);
    let projection_actions = crate::project(
        &policies.projection,
        &crate::ReviewProjection {
            head: Some(head.clone()),
            reviews,
            classification: classification.clone(),
            conflicts: Vec::new(),
            quality_report: None,
            change: Some(change.clone()),
            rule_labels: rule_labels(
                &rule_actions,
                &policies.projection.label_prefix,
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
    let rule_comments = comments::add_rule_comments(
        &mut plan,
        &policies,
        &target,
        (&facts, &pr_facts),
        snapshot.as_ref(),
        &base,
    );

    if parsed.dry_run {
        return Ok(comments::with_rule_comments(
            build_review_run_report(
                &base,
                &head,
                pull_request,
                &plan,
                &[],
                &[],
                &slots.expired,
                facts.trigger,
                false,
            ),
            &rule_comments,
        ));
    }

    ledger_writes::write_waivers(&mut broker, &target, &rule_actions.waivers, &reconciled)?;
    let ledger_writes::Recorded {
        skipped,
        rows_by_type,
    } = ledger_writes::record_requests(
        &mut broker,
        &target,
        &plan,
        base_commit.as_deref(),
        facts.trigger,
    )?;

    let _github_writes = crate::phase_telemetry::span("review_run_github_writes");
    let (performed, failure) =
        github::perform_writes(&mut broker, session_id, &target, &plan, &rows_by_type)?;
    let report = comments::with_rule_comments(
        build_review_run_report(
            &base,
            &head,
            pull_request,
            &plan,
            &performed,
            &skipped,
            &slots.expired,
            facts.trigger,
            true,
        ),
        &rule_comments,
    );
    if let Some(message) = failure {
        // The report still goes out: it names the operation that failed
        // and the row that went back to `abandoned`, which is what a
        // caller needs to decide whether to retry.
        print_json(&report)?;
        return Err(UsageError::Message(message));
    }
    github::record_observation(
        &mut broker,
        &target,
        snapshot.as_ref(),
        &eligible,
        &rule_actions,
        &rule_comments,
    )?;

    Ok(report)
}
