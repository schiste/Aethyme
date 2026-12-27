//! Comparing an installed binary with the repository.

use super::*;

pub(crate) fn inspect_version_with_binary(
    main_root: &Path,
    binary: BinaryBuild,
) -> VersionDriftReport {
    let integration_branch = PromoteConfig::load(main_root).branch;
    let repo_is_aethyme_source = is_aethyme_source_checkout(main_root);
    let repo = match GitRepo::discover(main_root) {
        Ok(repo) => repo,
        Err(error) => {
            let message = match error {
                GitError::NotARepository { .. } => {
                    "not inside a git repository; cannot compare CLI build to repo state"
                }
                GitError::TimedOut { .. } => {
                    "Git repository inspection timed out; cannot compare CLI build to repo state"
                }
                _ => {
                    "Git repository inspection unavailable; cannot compare CLI build to repo state"
                }
            };
            return VersionDriftReport {
                binary,
                repo_is_aethyme_source,
                integration_branch,
                integration_head: None,
                integration_describe: None,
                release_tag: None,
                status: VersionDriftStatus::Unknown,
                message: message.into(),
            };
        }
    };
    let integration_ref = format!("refs/heads/{integration_branch}");
    let integration_head = repo.resolve_ref(&integration_ref);
    let integration_describe = integration_head
        .as_deref()
        .and_then(|head| repo.describe_ref(head));
    let release_tag = integration_head
        .as_deref()
        .and_then(|head| repo.nearest_tag(head));

    if !repo_is_aethyme_source {
        return VersionDriftReport {
            binary,
            repo_is_aethyme_source,
            integration_branch,
            integration_head,
            integration_describe,
            release_tag,
            status: VersionDriftStatus::NotAethymeSource,
            message: "not an Aethyme source checkout; binary/source drift is not comparable here"
                .into(),
        };
    }

    let Some(integration) = integration_head.as_deref() else {
        return VersionDriftReport {
            binary,
            repo_is_aethyme_source,
            integration_branch,
            integration_head,
            integration_describe,
            release_tag,
            status: VersionDriftStatus::Unknown,
            message: "integration branch is missing; cannot compare CLI build to repo state".into(),
        };
    };

    let binary_commit = resolve_binary_commit(&repo, &binary);
    let Some(binary_commit) = binary_commit else {
        return VersionDriftReport {
            binary,
            repo_is_aethyme_source,
            integration_branch,
            integration_head: Some(integration.to_string()),
            integration_describe,
            release_tag,
            status: VersionDriftStatus::Unknown,
            message: "running CLI build did not expose a commit that resolves in this repo".into(),
        };
    };

    let binary_label = binary_label(&binary);
    let release_commit = release_tag
        .as_deref()
        .and_then(|tag| repo.resolve_ref(&format!("refs/tags/{tag}")));
    let integration_label = integration_describe
        .as_deref()
        .unwrap_or_else(|| short_commit(integration));
    let (status, message) = if binary_commit == integration {
        (
            VersionDriftStatus::Current,
            format!("running CLI {binary_label} matches {integration_branch} {integration_label}"),
        )
    } else if repo.is_ancestor(&binary_commit, integration) {
        if release_commit.as_deref() == Some(binary_commit.as_str()) {
            (
                VersionDriftStatus::ReleaseBehindIntegration,
                format!(
                    "running CLI is on release {}; {integration_branch} is at {integration_label} with newer unreleased broker changes",
                    binary_label
                ),
            )
        } else {
            (
                VersionDriftStatus::BehindIntegration,
                format!(
                    "running CLI {binary_label} is older than {integration_branch} {integration_label}; reinstall from integration or a newer release"
                ),
            )
        }
    } else if repo.is_ancestor(integration, &binary_commit) {
        (
            VersionDriftStatus::AheadOfIntegration,
            format!(
                "running CLI {binary_label} is newer than this repo's {integration_branch} {integration_label}"
            ),
        )
    } else {
        (
            VersionDriftStatus::Unknown,
            format!(
                "running CLI {binary_label} and {integration_branch} {integration_label} are unrelated; cannot determine drift"
            ),
        )
    };

    VersionDriftReport {
        binary,
        repo_is_aethyme_source,
        integration_branch,
        integration_head: Some(integration.to_string()),
        integration_describe,
        release_tag,
        status,
        message,
    }
}
