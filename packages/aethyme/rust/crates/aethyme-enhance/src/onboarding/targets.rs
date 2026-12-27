//! Which files onboarding is expected to write.

use super::*;

/// The deploy inventory is independent of repository contents. Callers
/// that only inspect paths must not build or serialize the artifacts.
pub(crate) const ONBOARDING_TARGETS: [&str; 6] = [
    ONBOARDING_JSON_PATH,
    ACT_STARTER_JSON_PATH,
    ONBOARDING_CLAUDE_PATH,
    ONBOARDING_CODEX_PATH,
    ACT_CLAUDE_PATH,
    ACT_CODEX_PATH,
];

/// Return deterministic onboarding artifacts for `repo_path` as ordered
/// (relative path, content) pairs — the Python `expected_onboarding_files`
/// dict in insertion order.
pub fn expected_onboarding_files(repo_path: &Path) -> Result<Vec<(String, String)>, String> {
    let artifact = build_onboarding_artifact(repo_path)?;
    expected_onboarding_files_from_artifact(artifact)
}

pub(in crate::onboarding) fn expected_onboarding_files_with_overrides(
    repo_path: &Path,
    overrides: &Value,
) -> Result<Vec<(String, String)>, String> {
    let artifact = build_onboarding_artifact_with_overrides(repo_path, overrides.clone())?;
    expected_onboarding_files_from_artifact(artifact)
}

fn expected_onboarding_files_from_artifact(
    artifact: Value,
) -> Result<Vec<(String, String)>, String> {
    let onboarding_markdown = render_onboarding_skill(&artifact)?;
    let act_artifact = build_act_starter_artifact(&artifact)?;
    let act_markdown = render_act_skill(&act_artifact)?;
    let contents = [
        format!("{}\n", pyjson::dumps_indent2(&artifact)),
        format!("{}\n", pyjson::dumps_indent2(&act_artifact)),
        onboarding_markdown.clone(),
        onboarding_markdown,
        act_markdown.clone(),
        act_markdown,
    ];
    Ok(ONBOARDING_TARGETS
        .into_iter()
        .zip(contents)
        .map(|(path, content)| (path.to_owned(), content))
        .collect())
}
