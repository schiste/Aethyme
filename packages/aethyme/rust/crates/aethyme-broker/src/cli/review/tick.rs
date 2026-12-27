//! Routing every open pull request.

use super::*;

/// Route every open pull request in a repository, once.
///
/// One bounded foreground pass, in the same shape as `watch pr tick` and for
/// the same reason: **the broker never starts a background poller.** A daemon
/// inside a coordination tool is a second thing to supervise, it holds the
/// machine-wide database open for its whole life, and it fails silently by
/// construction because nobody is watching the thing that watches. A command
/// that does one pass and exits can be run by cron, by a CI schedule, by a
/// hook, or by a person, and each of those already has a way to tell you it
/// stopped.
///
/// The bound matters as much as the pass. `--limit` caps how many pull requests
/// one invocation touches, so a repository with sixty open pull requests costs
/// a predictable number of provider calls rather than however many there happen
/// to be.
///
/// A pull request that fails is recorded and skipped, not fatal: one
/// unreachable pull request must not stop the other fifty-nine from being
/// routed.
pub(in super::super) fn run_review_tick(parsed: Parsed) -> Result<(), UsageError> {
    let repository = parsed
        .repository
        .clone()
        .ok_or_else(|| UsageError::Message("review tick requires --repo <owner/name>".into()))?;
    if parsed.session.is_none() && !parsed.dry_run {
        return Err(UsageError::Message(
            "review tick requires --session <id>, or --dry-run to plan only".into(),
        ));
    }
    let limit = parsed.limit.unwrap_or(20).clamp(1, 100);

    let root = {
        let broker = open_broker(true)?;
        broker.main_root().to_path_buf()
    };
    let open = list_open_pull_requests(&root, &repository, limit)?;

    let mut visited = Vec::new();
    for pull_request in &open {
        let mut one = parsed.clone();
        one.pr_number = Some(*pull_request);
        // A sweep stands in no pull request's checkout, so it always reads the
        // change from the provider.
        one.from_provider = true;
        match run_review_run(one) {
            Ok(report) => visited.push(serde_json::json!({
                "pull_request": pull_request,
                "trigger": report.get("trigger").cloned(),
                // The head every handoff below was decided against. An adapter
                // needs it to check out the right commit and to close the row
                // it was actually handed, rather than whatever the most recent
                // push made current in between.
                "head": report.get("head").cloned(),
                "requested": report
                    .get("plan")
                    .and_then(|plan| plan.get("ledger"))
                    .cloned(),
                // Carried whole, not counted: a sweep exists so that one
                // adapter invocation can start every review it produced, and a
                // count would force the adapter to re-run `review run` per
                // pull request to learn what it was handed.
                "chau7_handoff": report.get("chau7_handoff").cloned(),
                // Carried for the same reason as the handoffs: the adapter
                // performs both, and a sweep that reported only what to start
                // would leak a tab per finished review across the repository.
                "chau7_teardown": report.get("chau7_teardown").cloned(),
                "expired": report.get("expired").cloned(),
                "ok": true,
            })),
            // A pull request that cannot be routed is reported and left
            // behind. Stopping here would let one unreachable pull request
            // decide that none of the others get reviewed.
            Err(error) => visited.push(serde_json::json!({
                "pull_request": pull_request,
                "ok": false,
                "error": match error {
                    UsageError::Message(message) => message,
                    UsageError::Exit { message, .. } => message,
                    UsageError::Help => "usage".to_string(),
                    UsageError::SilentExit(code) => format!("exited with code {code}"),
                },
            })),
        }
    }

    print_json(&serde_json::json!({
        "repository": repository,
        "limit": limit,
        "open_pull_requests": open.len(),
        "performed": !parsed.dry_run,
        "visited": visited,
    }))
}

/// Open pull request numbers, oldest first, capped.
///
/// Oldest first so a repository with more open pull requests than `--limit`
/// makes progress on a fixed set rather than re-routing whatever happens to be
/// newest every pass and never reaching the rest.
pub(in super::super) fn list_open_pull_requests(
    root: &Path,
    repository: &str,
    limit: u32,
) -> Result<Vec<i64>, UsageError> {
    let output = std::process::Command::new("gh")
        .current_dir(root)
        .args([
            "pr",
            "list",
            "--repo",
            repository,
            "--state",
            "open",
            "--limit",
            &limit.to_string(),
            "--json",
            "number",
        ])
        .output()
        .map_err(|error| UsageError::Message(format!("gh pr list: {error}")))?;
    if !output.status.success() {
        return Err(UsageError::Message(format!(
            "cannot list open pull requests in {repository}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let json: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| UsageError::Message(format!("gh pr list returned no JSON: {error}")))?;
    let mut numbers: Vec<i64> = json
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row["number"].as_i64())
                .collect()
        })
        .unwrap_or_default();
    numbers.sort_unstable();
    Ok(numbers)
}

/// The tab snapshot, or none.
///
/// An absent snapshot is not an error: it means "no tabs", and routing then
/// defers every Chau7 review rather than spawning into a workspace it cannot
/// see. That is the safe reading, and it is what makes `review run` usable from
/// a cron that has no Chau7 access at all -- it still records, mentions bots,
/// and projects.
pub(in super::super) fn read_tab_snapshot(
    parsed: &Parsed,
) -> Result<Vec<crate::Chau7Tab>, UsageError> {
    let Some(path) = parsed.tabs_file.as_deref() else {
        return Ok(Vec::new());
    };
    let raw = std::fs::read_to_string(path)
        .map_err(|error| UsageError::Message(format!("cannot read {}: {error}", path.display())))?;
    serde_json::from_str(&raw).map_err(|error| {
        UsageError::Message(format!(
            "tab snapshot is not a Chau7 tab_list array: {error}"
        ))
    })
}

#[allow(clippy::too_many_arguments)]
pub(in super::super) fn build_review_run_report(
    base: &str,
    head: &str,
    pull_request: i64,
    plan: &crate::ReviewExecutionPlan,
    performed: &[serde_json::Value],
    skipped: &[serde_json::Value],
    expired: &[crate::ExpiredReview],
    trigger: Option<crate::ReviewTrigger>,
    executed: bool,
) -> serde_json::Value {
    serde_json::json!({
        "base": base,
        "head": head,
        "pull_request": pull_request,
        // Which transition this tick decided had happened. Absent when the
        // provider could not be reached, which is itself worth seeing: the
        // whole rule set then ran against a change nobody could describe.
        "trigger": trigger,
        "plan": plan,
        "performed": executed,
        "github_operations": performed,
        "already_recorded": skipped,
        // Reviews this tick stopped waiting for, and therefore may re-ask. An
        // entry here every tick means something starts reviews and never
        // reports back, which is worth more attention than the retry it causes.
        "expired": expired,
        // The one thing the broker cannot do itself. An adapter with Chau7
        // access starts these, then closes each row with
        // `aethyme broker advanced review state --repo <r> --pr <n> --type <t> --state <s>`.
        "chau7_handoff": plan.chau7,
        // Tabs to close, performed before `chau7_handoff` is started: a tick
        // may reclaim a dimension's workspace and dispatch a new review of
        // that same dimension into it, and the other order spawns into an
        // occupied directory.
        "chau7_teardown": plan.chau7_close,
    })
}
