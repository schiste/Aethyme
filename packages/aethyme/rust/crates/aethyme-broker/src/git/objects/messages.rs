//! Messages and summaries of commits.

use super::*;

impl GitRepo {
    /// One commit's subject line.
    pub fn commit_subject(&self, commit: &str) -> Result<String, GitError> {
        run_git(&self.root, &["log", "-1", "--format=%s", commit])
    }

    /// Read one commit's complete message without diff or decoration.
    pub fn commit_message(&self, commit: &str) -> Result<String, GitError> {
        run_git(&self.root, &["show", "-s", "--format=%B", commit])
    }

    /// One-line summaries (short-sha + subject) of `from..to`, newest
    /// first, capped at `limit` — the submit preflight's "exactly what
    /// will be submitted" listing.
    pub fn commit_summaries(
        &self,
        from: &str,
        to: &str,
        limit: usize,
    ) -> Result<Vec<String>, GitError> {
        let range = format!("{from}..{to}");
        let n = format!("--max-count={limit}");
        let out = run_git(
            &self.root,
            &["log", "--oneline", "--no-decorate", &n, &range],
        )?;
        Ok(out.lines().map(str::to_string).collect())
    }

    pub(in super::super) fn logged_commits(
        &self,
        range: &[&str],
    ) -> Result<Vec<LoggedCommit>, GitError> {
        let mut args = vec!["log", "--format=%H%x1f%ct%x1f%s"];
        args.extend_from_slice(range);
        Ok(run_git(&self.root, &args)?
            .lines()
            .filter_map(|line| {
                let mut fields = line.splitn(3, '\u{1f}');
                let sha = fields.next()?.to_string();
                let seconds = fields.next()?.parse::<i64>().ok()?;
                Some(LoggedCommit {
                    sha,
                    committed_at_ms: seconds.saturating_mul(1000),
                    subject: fields.next().unwrap_or_default().to_string(),
                })
            })
            .collect())
    }
}
