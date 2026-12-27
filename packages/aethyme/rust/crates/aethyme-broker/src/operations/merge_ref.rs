//! Measuring the pull request merge ref.

use super::*;

/// Opt-in measurement of the provider read a future ref-scoped merge would
/// need. The result is deliberately not used to choose today's lock: this
/// probe measures the cost without changing the conservative repository-wide
/// policy or making a merge depend on a second provider call.
fn measure_pr_merge_ref_enabled(main_root: &Path) -> bool {
    let Ok(Some((_, text))) =
        aethyme_config::read_config_toml(&main_root.join(aethyme_config::CONFIG_DIR), "config")
    else {
        return false;
    };
    let Ok(value) = text.parse::<toml::Value>() else {
        return false;
    };
    value
        .get("coordination")
        .and_then(|section| section.get("measure_pr_merge_ref"))
        .and_then(toml::Value::as_bool)
        .unwrap_or(false)
}

#[derive(Debug, Clone, Copy)]
pub(super) struct RefDeterminationMeasurement {
    pub(super) duration_ms: i64,
    pub(super) succeeded: bool,
}

pub(super) fn measure_pr_merge_ref_determination(
    main_root: &Path,
    cwd: &Path,
    args: &[String],
    github_target: Option<&crate::ResolvedGithubTarget>,
) -> Option<RefDeterminationMeasurement> {
    if !measure_pr_merge_ref_enabled(main_root) || !is_github_pull_request_merge(args) {
        return None;
    }
    let selector = first_positional(args.get(2..)?)?;
    let target = github_target?;
    let started = Instant::now();
    let mut command = provider_command(OperationProvider::Github);
    command
        .args(["pr", "view", selector, "--json", "baseRefName"])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env("GH_REPO", &target.display_slug);
    let succeeded = command
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    Some(RefDeterminationMeasurement {
        duration_ms: started.elapsed().as_millis() as i64,
        succeeded,
    })
}
