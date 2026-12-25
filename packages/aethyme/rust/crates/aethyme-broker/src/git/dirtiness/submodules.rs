//! Submodules, which hide work from a status.

use super::*;

impl GitRepo {
    /// Gitlink paths in both the committed HEAD tree and every index stage.
    /// The archive stores superproject commits and patches, not child Git
    /// object stores, so cleanup must not treat a missing index entry as proof
    /// that no submodule content belongs to this checkout.
    pub(crate) fn tracked_submodule_paths(&self) -> Result<Vec<String>, GitError> {
        require_trustworthy_porcelain()?;
        const HEAD_ARGS: &[&str] = &["ls-tree", "-r", "--full-tree", "-z", "HEAD"];
        const INDEX_ARGS: &[&str] = &["ls-files", "--stage", "--full-name", "-z"];
        let deadline = Instant::now() + Duration::from_secs(15);
        let run = |args: &[&str]| -> Result<Vec<u8>, GitError> {
            let mut command = git_command();
            command
                .args(args)
                .current_dir(&self.root)
                .env("GIT_OPTIONAL_LOCKS", "0");
            let output = run_git_process_output_limited(
                &mut command,
                args,
                deadline,
                MAX_GIT_BATCH_OUTPUT_BYTES,
            )?;
            if !output.status.success() {
                return Err(GitError::Git {
                    args: args.join(" "),
                    stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
                });
            }
            Ok(output.stdout)
        };
        let mut paths = parse_tree_gitlinks(&run(HEAD_ARGS)?, HEAD_ARGS)?;
        paths.extend(parse_index_gitlinks(&run(INDEX_ARGS)?, INDEX_ARGS)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }

    /// Whether this checkout or its repository-wide Git directory retains a
    /// submodule metadata root. Such metadata may hold child objects even if
    /// the corresponding gitlink was removed from HEAD and the index.
    pub(crate) fn has_submodule_git_metadata(&self) -> Result<bool, GitError> {
        let worktree_git_dir =
            worktree_git_dir(&self.root).ok_or_else(|| GitError::UntrustedOutput {
                detail:
                    "cannot establish the checkout Git directory for submodule metadata inspection"
                        .into(),
            })?;
        let mut git_dirs = vec![worktree_git_dir, self.git_common_dir()?];
        git_dirs.sort();
        git_dirs.dedup();
        for git_dir in git_dirs {
            let modules = git_dir.join("modules");
            match std::fs::symlink_metadata(&modules) {
                Ok(_) => return Ok(true),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(GitError::Spawn {
                        args: format!("inspect {}", modules.display()),
                        source,
                    });
                }
            }
        }
        Ok(false)
    }
}
