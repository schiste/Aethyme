//! The policy requirement and issue lookups.

use super::*;

impl GithubIssueSet<'_> {
    /// Read policy from the target's current default-branch commit, pinned by
    /// SHA so a worktree or a branch name supplied by the caller cannot grant
    /// permission. A missing or unreadable config denies.
    pub fn require_issue_sets_policy(&self) -> Result<(), String> {
        let commits = self.read(&format!("repos/{}/commits?per_page=1", self.repository))?;
        let sha = commits
            .as_array()
            .and_then(|items| items.first())
            .and_then(|item| item.get("sha"))
            .and_then(Value::as_str)
            .filter(|sha| {
                matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit())
            })
            .ok_or("cannot resolve the target repository default-branch commit")?;
        let path = format!(
            "repos/{}/contents/.aethyme/config.toml?ref={sha}",
            self.repository
        );
        let output = crate::operations::github_command()
            .args([
                "api",
                "--hostname",
                "github.com",
                "-H",
                "Accept: application/vnd.github.raw+json",
                &path,
            ])
            .output()
            .map_err(|error| format!("cannot read target issue policy: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "{ISSUE_SETS_POLICY_KEY} denied: target policy is absent or unreadable"
            ));
        }
        if output.stdout.len() > 1024 * 1024 {
            return Err("target issue policy exceeds 1 MiB".into());
        }
        let text =
            std::str::from_utf8(&output.stdout).map_err(|_| "target issue policy is not UTF-8")?;
        if !policy_allows_issue_sets(text)? {
            return Err(format!(
                "{ISSUE_SETS_POLICY_KEY} denied: set issue_sets = \"allow\" under [issue_workflows] on the target default branch"
            ));
        }
        Ok(())
    }

    pub(super) fn issue(&self, number: u64) -> Result<Value, String> {
        let issue = self.read(&format!("repos/{}/issues/{number}", self.repository))?;
        if issue.get("pull_request").is_some()
            || issue.get("number").and_then(Value::as_u64) != Some(number)
        {
            return Err(format!("#{number} is not the requested issue"));
        }
        Ok(issue)
    }

    pub(super) fn database_id(&self, number: u64) -> Result<u64, String> {
        self.issue(number)?
            .get("id")
            .and_then(Value::as_u64)
            .filter(|id| *id > 0)
            .ok_or_else(|| format!("issue #{number} has no valid database ID"))
    }
}
