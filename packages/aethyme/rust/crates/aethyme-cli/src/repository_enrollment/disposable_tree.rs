//! The throwaway clone of the upstream tree.

use super::*;

pub(super) struct DisposableRemoteTree {
    pub(super) _temporary: tempfile::TempDir,
    pub(super) root: PathBuf,
}

impl DisposableRemoteTree {
    pub(super) fn new(
        source_repo: &Path,
        remote: &str,
        remote_default: &aethyme_broker::RemoteDefaultBranch,
    ) -> Result<Self, String> {
        let temporary = tempfile::Builder::new()
            .prefix("aethyme-enrollment-plan-")
            .tempdir()
            .map_err(|error| format!("create disposable enrollment plan: {error}"))?;
        let root = temporary.path().join("repository");
        run_git_external(
            source_repo,
            // --no-local: take objects through git's pack transport rather than copying
            // loose object files. A file copy races any repack of the source (such as
            // `git gc --auto` after a commit) and fails with "failed to copy file".
            &["clone", "--quiet", "--no-checkout", "--no-local"],
            Some(&root),
        )?;
        let origin_url = git_output(source_repo, &["remote", "get-url", remote])?;
        run_git(&root, &["remote", "set-url", "origin", &origin_url])?;
        let fetched = Command::new("git")
            .args([
                "fetch",
                "--quiet",
                "--no-write-commit-graph",
                "origin",
                &remote_default.ref_name,
            ])
            .current_dir(&root)
            .output()
            .map_err(|error| format!("fetch remote enrollment base: {error}"))?;
        if !fetched.status.success() {
            return Err(
                "fetch remote enrollment base failed; credentials and remote output are omitted"
                    .into(),
            );
        }
        run_git(
            &root,
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "checkout",
                "--quiet",
                "--detach",
                &remote_default.sha,
            ],
        )?;
        Ok(Self {
            _temporary: temporary,
            root,
        })
    }

    pub(super) fn relation(
        &self,
        local: Option<&str>,
        upstream: &str,
    ) -> Result<(u64, u64), String> {
        let Some(local) = local else {
            return Ok((0, 0));
        };
        let counts = git_output(
            &self.root,
            &[
                "rev-list",
                "--left-right",
                "--count",
                &format!("{local}...{upstream}"),
            ],
        )?;
        let mut parts = counts.split_whitespace();
        let ahead = parts
            .next()
            .ok_or("missing local-ahead count")?
            .parse::<u64>()
            .map_err(|error| format!("parse local-ahead count: {error}"))?;
        let behind = parts
            .next()
            .ok_or("missing local-behind count")?
            .parse::<u64>()
            .map_err(|error| format!("parse local-behind count: {error}"))?;
        Ok((ahead, behind))
    }
}
