//! Tags and descriptions of a ref.

use super::*;

impl GitRepo {
    /// Human-readable description of `rev` using the repository's tags
    /// when available, falling back to an abbreviated commit.
    pub fn describe_ref(&self, rev: &str) -> Option<String> {
        run_git(&self.root, &["describe", "--tags", "--always", rev])
            .ok()
            .filter(|value| !value.is_empty())
    }

    /// Nearest reachable release tag for `rev`, if the repository has
    /// one. Used only for operator-facing version drift classification.
    pub fn nearest_tag(&self, rev: &str) -> Option<String> {
        run_git(&self.root, &["describe", "--tags", "--abbrev=0", rev])
            .ok()
            .filter(|value| !value.is_empty())
    }

    /// Seconds since `reference` last moved, from its reflog, falling back
    /// to the age of `FETCH_HEAD`. `None` when neither is recorded.
    pub fn ref_age_seconds(&self, reference: &str) -> Option<u64> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs();
        let from_reflog = run_git(
            &self.root,
            &[
                "reflog",
                "show",
                "-1",
                "--date=unix",
                "--format=%gd",
                reference,
            ],
        )
        .ok()
        .and_then(|line| {
            let start = line.rfind('{')? + 1;
            let end = line.rfind('}')?;
            line.get(start..end)?.parse::<u64>().ok()
        });
        let moved = from_reflog.or_else(|| {
            let path = run_git(&self.root, &["rev-parse", "--git-path", "FETCH_HEAD"]).ok()?;
            let path = std::path::PathBuf::from(path);
            let path = if path.is_absolute() {
                path
            } else {
                self.root.join(path)
            };
            std::fs::metadata(path)
                .ok()?
                .modified()
                .ok()?
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .map(|since| since.as_secs())
        })?;
        Some(now.saturating_sub(moved))
    }

    /// Unix seconds of HEAD's commit time, for reporting how long a checkout
    /// has sat untouched.
    pub fn head_committed_at(&self) -> Result<i64, GitError> {
        let text = run_git(&self.root, &["log", "-1", "--format=%ct", "HEAD"])?;
        Ok(text.trim().parse().unwrap_or(0))
    }
}
