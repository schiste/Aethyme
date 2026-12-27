//! The facts the decision plane reads about a change.

use super::*;

/// Everything the decision plane reads about a change, gathered for real.
///
/// The trigger and the provider-supplied facts used to be hardcoded here, which
/// meant every rule keyed on `on`, `from_fork` or `first_time_contributor`
/// parsed, loaded, and never matched. Returns the snapshot alongside the facts
/// so the caller can record the observation once the tick has acted on it.
/// `snapshot` is [`read_pull_request_snapshot`]'s answer, read by the caller
/// alongside its other provider reads. Without one the transition is taken as
/// an opening, which asks for more rather than less, and whose pull request it
/// is stays unknown.
pub(in super::super) fn gather_change_facts(
    store_root: &Path,
    snapshot: Option<crate::ProviderPullRequest>,
    paths: Vec<String>,
    paths_complete: bool,
    classification: crate::CommitClassification,
    previous: Option<&crate::PullRequestObservation>,
) -> (crate::ChangeFacts, Option<crate::ProviderPullRequest>) {
    let Some(snapshot) = snapshot else {
        return (
            crate::ChangeFacts {
                trigger: Some(crate::ReviewTrigger::PullRequestOpened),
                authored_by_model: classification.model.clone(),
                paths,
                paths_complete,
                classification,
                from_fork: None,
                first_time_contributor: None,
                change: None,
            },
            None,
        );
    };
    let descends = previous.is_some_and(|previous| {
        head_descends_from(store_root, &previous.head_commit, &snapshot.head_commit)
    });
    let facts = crate::ChangeFacts {
        trigger: Some(crate::derive_trigger(previous, &snapshot, descends)),
        paths,
        paths_complete,
        authored_by_model: classification.model.clone(),
        classification,
        from_fork: snapshot.from_fork,
        first_time_contributor: crate::first_time_contributor(
            snapshot.author_association.as_deref(),
        ),
        change: None,
    };
    (facts, Some(snapshot))
}

/// Read the pull request facts the projection needs, with read-only `gh`.
///
/// Read-only GitHub inspection runs directly; only writes go through the
/// coordinated lane. A repository whose `gh` is unauthenticated, or a pull
/// request that does not exist, is not a hard failure here: the projection then
/// sees an empty pull request and plans to create its comment and labels, which
/// the coordinated write refuses loudly if it was wrong. Guessing quietly is
/// what this avoids.
///
/// One observation *is* a hard failure, and `owned_comment_from_view` says why.
pub(in super::super) fn read_pull_request_facts(
    root: &Path,
    repository: &str,
    pull_request: i64,
) -> Result<crate::PrProjectionFacts, UsageError> {
    let mut facts = crate::PrProjectionFacts {
        pull_request,
        ..Default::default()
    };
    // These provider reads are independent. Start the label lookup and the
    // `gh` identity lookup first so their network latency overlaps the PR
    // view; collect all of them before planning any writes, including when
    // any provider call fails.
    let spawn_read = |args: &[&str]| {
        std::process::Command::new("gh")
            .current_dir(root)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
    };
    let labels = spawn_read(&[
        "label", "list", "--repo", repository, "--limit", "200", "--json", "name",
    ]);
    let viewer = spawn_read(&["api", "user", "--jq", ".login"]);
    let view = std::process::Command::new("gh")
        .current_dir(root)
        .args([
            "pr",
            "view",
            &pull_request.to_string(),
            "--repo",
            repository,
            "--json",
            "labels,comments",
        ])
        .output();
    let labels = labels.and_then(|child| child.wait_with_output());
    let viewer = viewer.and_then(|child| child.wait_with_output()).ok();
    if let Ok(output) = view
        && output.status.success()
        && let Ok(json) = serde_json::from_slice::<serde_json::Value>(&output.stdout)
    {
        facts.current_labels = json["labels"]
            .as_array()
            .map(|labels| {
                labels
                    .iter()
                    .filter_map(|label| label["name"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        facts.owned_comment = owned_comment_from_view(
            repository,
            pull_request,
            json["comments"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[]),
        )?;
        facts.rule_comments = rule_comments_from_view(
            viewer,
            json["comments"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[]),
        );
    }
    if let Ok(output) = labels
        && output.status.success()
        && let Ok(json) = serde_json::from_slice::<serde_json::Value>(&output.stdout)
        && let Some(array) = json.as_array()
    {
        facts.repository_labels = array
            .iter()
            .filter_map(|label| label["name"].as_str().map(String::from))
            .collect();
    }
    Ok(facts)
}

/// The pull request's unified diff as lines, read-only; `None` when it cannot
/// be read.
pub(super) fn read_pull_request_diff(
    root: &Path,
    repository: &str,
    pull_request: i64,
) -> Option<Vec<String>> {
    std::process::Command::new("gh")
        .current_dir(root)
        .args([
            "pr",
            "diff",
            &pull_request.to_string(),
            "--repo",
            repository,
            "--color",
            "never",
        ])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(String::from)
                .collect::<Vec<_>>()
        })
}

/// The pull request's current head, read-only; `None` when it cannot be read.
pub(super) fn read_pull_request_head(
    root: &Path,
    repository: &str,
    pull_request: i64,
) -> Option<String> {
    let output = std::process::Command::new("gh")
        .current_dir(root)
        .args([
            "pr",
            "view",
            &pull_request.to_string(),
            "--repo",
            repository,
            "--json",
            "headRefOid",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    json["headRefOid"].as_str().map(String::from)
}
