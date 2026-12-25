//! The labels of the pull request of a session branch.

use super::*;

/// The labels of this session's open pull request, read-only; `None` when
/// they cannot be read.
///
/// `gh pr list --head <branch>` matches the branch name in any repository, so
/// a fork's pull request with the same branch name could stand in for ours and
/// lend its labels. The pull request number the broker recorded is looked up
/// directly; with none recorded, only a same-repository pull request is taken.
pub(super) fn read_branch_pull_request_labels(
    main_root: &Path,
    repository: &str,
    branch: &str,
    recorded: Option<i64>,
) -> Option<Vec<String>> {
    let mut command = std::process::Command::new("gh");
    command.current_dir(main_root);
    match recorded {
        Some(number) => command.args([
            "pr",
            "view",
            &number.to_string(),
            "--repo",
            repository,
            "--json",
            "labels,headRefName,isCrossRepository,state",
        ]),
        None => command.args([
            "pr",
            "list",
            "--repo",
            repository,
            "--head",
            branch,
            "--state",
            "open",
            "--json",
            "labels,headRefName,isCrossRepository,state",
            "--limit",
            "30",
        ]),
    };
    let output = command
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    labels_of_same_repository_pull_request(&value, branch)
}

/// The labels of the first same-repository open pull request on `branch` in
/// `gh pr view` (an object) or `gh pr list` (an array) output.
pub(super) fn labels_of_same_repository_pull_request(
    value: &serde_json::Value,
    branch: &str,
) -> Option<Vec<String>> {
    let candidates: Vec<&serde_json::Value> = match value {
        serde_json::Value::Array(items) => items.iter().collect(),
        object => vec![object],
    };
    candidates.into_iter().find_map(|pr| {
        let ours = pr["headRefName"].as_str() == Some(branch)
            && pr["isCrossRepository"].as_bool() == Some(false)
            && pr["state"]
                .as_str()
                .is_some_and(|state| state.eq_ignore_ascii_case("open"));
        ours.then(|| {
            pr.get("labels")?.as_array().map(|labels| {
                labels
                    .iter()
                    .filter_map(|label| label.get("name")?.as_str().map(String::from))
                    .collect()
            })
        })
        .flatten()
    })
}
