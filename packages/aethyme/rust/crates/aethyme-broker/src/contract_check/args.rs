//! Parsing arguments and finding the repository.

use super::*;

pub(super) fn parse_args(args: &[String]) -> Result<Option<Args>, String> {
    let mut parsed = Args {
        base: "origin/main".to_string(),
        pr_body: None,
        commit_messages: false,
        merged_pr: false,
        committed: false,
        consumers_doc: None,
    };
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-h" | "--help" => return Ok(None),
            "--base" => {
                index += 1;
                parsed.base = args
                    .get(index)
                    .ok_or_else(|| "--base requires a value".to_string())?
                    .clone();
            }
            "--pr-body" => {
                index += 1;
                parsed.pr_body = Some(PathBuf::from(
                    args.get(index)
                        .ok_or_else(|| "--pr-body requires a value".to_string())?,
                ));
            }
            "--committed" => parsed.committed = true,
            "--commit-messages" => parsed.commit_messages = true,
            "--merged-pr" => parsed.merged_pr = true,
            "--consumers-doc" => {
                index += 1;
                parsed.consumers_doc =
                    Some(PathBuf::from(args.get(index).ok_or_else(|| {
                        "--consumers-doc requires a value".to_string()
                    })?));
            }
            other => return Err(format!("unknown argument: {other}")),
        }
        index += 1;
    }
    Ok(Some(parsed))
}

/// The messages of the commits in `<base>..HEAD`: the broker path, where a
/// submission has no PR body and the decision travels in a commit.
pub(super) fn commit_message_source(repo_root: &Path, base: &str) -> DecisionSource {
    let range = format!("{base}..HEAD");
    let label = format!("commit messages {range}");
    let output = crate::git::git_command()
        .args(["log", "--format=%B", &range, "--"])
        .current_dir(repo_root)
        .output();
    let text = match output {
        Ok(output) if output.status.success() => {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        }
        Ok(output) => Err(format!(
            "git log failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )),
        Err(error) => Err(format!("git log failed to spawn: {error}")),
    };
    DecisionSource { label, text }
}

/// The worktree root the diff and the registry are read from. Uses the
/// *current* worktree (not the main checkout): broker sessions run this
/// gate inside their own worktree, where the diff under review lives.
pub(super) fn repo_root() -> Result<PathBuf, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let repo =
        crate::GitRepo::discover(&cwd).map_err(|e| format!("not inside a git repository: {e}"))?;
    Ok(repo.root().to_path_buf())
}

pub(super) fn text_consumer_checks(repo_root: &Path) -> Vec<(PathBuf, &'static [&'static str])> {
    TEXT_CONSUMER_PATHS
        .iter()
        .map(|relative| (repo_root.join(relative), STALE_PYTHON_INVOCATIONS))
        .collect()
}
