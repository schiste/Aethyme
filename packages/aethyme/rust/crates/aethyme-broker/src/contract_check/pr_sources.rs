//! Decision sources of the pull requests of a commit.

use super::*;

/// The bodies of the pull requests GitHub associates with HEAD.
///
/// On main HEAD is the merge (or squash) commit of the PR that was just
/// merged, and that PR's body is where the repository's convention puts the
/// decision. A failed lookup is a source with a reason, not an empty body:
/// the check must not pass because it could not see.
pub(super) fn associated_pull_request_sources(repo_root: &Path) -> Vec<DecisionSource> {
    let head = match crate::git::git_command()
        .args(["rev-parse", "HEAD"])
        .current_dir(repo_root)
        .output()
    {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        }
        _ => {
            return vec![DecisionSource {
                label: "pull requests associated with HEAD".to_string(),
                text: Err("could not resolve HEAD".to_string()),
            }];
        }
    };
    let short = &head[..head.len().min(12)];
    let label = format!("pull requests associated with HEAD {short}");
    let output = std::process::Command::new("gh")
        .args([
            "api",
            &format!("repos/{{owner}}/{{repo}}/commits/{head}/pulls"),
        ])
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(std::process::Stdio::null())
        .current_dir(repo_root)
        .output();
    let result = match output {
        Err(error) => Err(format!(
            "could not run `gh` ({error}); the lookup needs the GitHub CLI and a \
             token (GH_TOKEN)"
        )),
        Ok(output) if !output.status.success() => Err(format!(
            "`gh api repos/{{owner}}/{{repo}}/commits/{short}/pulls` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )),
        Ok(output) => associated_pull_requests(&String::from_utf8_lossy(&output.stdout)),
    };
    match result {
        Err(reason) => vec![DecisionSource {
            label,
            text: Err(reason),
        }],
        Ok(pulls) if pulls.is_empty() => vec![DecisionSource {
            label,
            text: Err("GitHub associates no pull request with this commit".to_string()),
        }],
        Ok(pulls) => pulls
            .into_iter()
            .map(|(number, body)| DecisionSource {
                label: format!("PR #{number} body (associated with HEAD {short})"),
                text: Ok(body),
            })
            .collect(),
    }
}
