//! `review boundary-check`: the `[review.boundaries]` decision for one branch,
//! as an exit code a CI job can require.

use super::*;

/// Exit non-zero when the change between `--base` and `--head` (default `HEAD`) crosses a boundary
/// in `error` mode, or cannot be measured in `error` mode.
///
/// The policy is read from the base commit, never from the change: a pull
/// request must not be able to loosen the boundary it is checked against.
/// `--worktree-policy` reads it from the working tree instead, to try a policy
/// before it is merged. A base without `[review.boundaries]` has nothing to
/// enforce and passes.
///
/// Needs no broker store and no session, so a fresh CI checkout can run it.
pub(super) fn run_review_boundary_check(parsed: Parsed) -> Result<(), UsageError> {
    let _span = crate::phase_telemetry::span("review_boundary_check");
    let base = parsed.base.clone().ok_or_else(|| {
        UsageError::Message(
            "review boundary-check requires --base <ref>, the branch the change is measured \
             against"
                .into(),
        )
    })?;
    let cwd = std::env::current_dir().map_err(|error| {
        UsageError::Message(format!("cannot read the working directory: {error}"))
    })?;
    let root = std::path::PathBuf::from(
        git_output(&cwd, &["rev-parse", "--show-toplevel"])?
            .trim()
            .to_string(),
    );
    let head_ref = parsed.head.clone().unwrap_or_else(|| "HEAD".to_string());
    let head = git_output(
        &root,
        &["rev-parse", "--verify", &format!("{head_ref}^{{commit}}")],
    )?
    .trim()
    .to_string();
    // The base must resolve to a commit before anything is read from it: an
    // unresolvable ref is an error, never "no policy".
    let base_commit = git_output(
        &root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{base}^{{commit}}"),
        ],
    )?
    .trim()
    .to_string();
    let policy_label = if parsed.worktree_policy {
        ".aethyme/config (working tree)".to_string()
    } else {
        format!("{base_commit}:.aethyme/config")
    };
    // Same loaders as the push path: any accepted config format, ambiguity and
    // read failures are errors, and only a proven-absent file is the default.
    let policy = if parsed.worktree_policy {
        crate::ChangeClassificationPolicy::load(&root).map_err(to_usage)?
    } else {
        let repo = crate::GitRepo::discover(&root)
            .map_err(|error| UsageError::Message(format!("cannot open the repository: {error}")))?;
        let text = repo
            .config_at_resolved_commit_checked(&base_commit, "config")
            .map_err(|error| {
                UsageError::Message(format!("cannot read the policy at {base_commit}: {error}"))
            })?;
        match text {
            None => crate::ChangeClassificationPolicy::default(),
            Some(text) => {
                let toml = text.toml_text().map_err(|error| {
                    UsageError::Message(format!("invalid policy at {base_commit}: {error}"))
                })?;
                crate::ChangeClassificationPolicy::from_toml_str(&toml, &policy_label)
                    .map_err(to_usage)?
            }
        }
    };
    let mut labels = parsed.labels.clone();
    if let (Some(pr), Some(repository)) = (parsed.pr_number, parsed.repository.as_deref()) {
        labels.extend(
            read_pull_request_labels(&root, repository, pr).ok_or_else(|| {
                UsageError::Message(format!(
                    "cannot read the labels of pull request {pr} from {repository}; pass them with \
                 --label instead"
                ))
            })?,
        );
    }
    let finding =
        crate::session_push::measure_boundary(&root, &base_commit, &head, &policy, &labels)
            .map_err(|error| {
                UsageError::Message(format!("cannot measure [review.boundaries]: {error}"))
            })?;
    let refused = finding
        .as_ref()
        .is_some_and(|finding| finding.refuses_in_error_mode());
    let message = match (&finding, &policy.boundaries) {
        (Some(finding), Some(boundaries)) if refused => Some(finding.refusal_message(boundaries)),
        _ => None,
    };
    if parsed.json {
        print_json(&serde_json::json!({
            "base": base,
            "head": head,
            "policy": policy_label,
            "configured": finding.is_some(),
            "level": policy.boundaries.as_ref().map(|b| b.level.as_str()),
            "boundary": finding,
            "refused": refused,
            "message": message,
        }))?;
    } else {
        match &finding {
            None => out!("No [review.boundaries] in {policy_label}; nothing to check."),
            Some(finding) => {
                out!(
                    "{} (level: {})",
                    finding.summary_line().replace("**", ""),
                    finding.level.as_str()
                );
                if finding.status == crate::BoundaryStatus::Allowed {
                    out!("  {}", finding.reason);
                }
            }
        }
    }
    match message {
        Some(message) => Err(UsageError::Message(message)),
        None => Ok(()),
    }
}

/// The labels of one pull request, read-only; `None` when they cannot be read.
fn read_pull_request_labels(
    root: &Path,
    repository: &str,
    pull_request: i64,
) -> Option<Vec<String>> {
    let output = std::process::Command::new("gh")
        .current_dir(root)
        .args([
            "pr",
            "view",
            &pull_request.to_string(),
            "--repo",
            repository,
            "--json",
            "labels",
        ])
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    Some(
        value
            .get("labels")?
            .as_array()?
            .iter()
            .filter_map(|label| label.get("name")?.as_str().map(String::from))
            .collect(),
    )
}
