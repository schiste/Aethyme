//! A disposable checkout of one commit.

use super::*;

impl GitRepo {
    /// Materialize one commit in independently owned metadata, without hooks,
    /// templates, inherited Git configuration, filters or linked registration.
    pub(crate) fn isolated_checkout_at(
        &self,
        destination: &Path,
        commit: &str,
    ) -> Result<GitRepo, GitError> {
        let invalid = |message| graph_snapshot_error(message);
        let object_format = graph_snapshot_object_format(commit)?;
        let source = self
            .root
            .to_str()
            .ok_or_else(|| invalid("non-UTF-8 source path"))?;
        let target = destination
            .to_str()
            .ok_or_else(|| invalid("non-UTF-8 target path"))?;
        if destination.exists() || std::fs::symlink_metadata(destination).is_ok() {
            return Err(invalid("graph snapshot destination must not exist"));
        }
        let object_format_arg = format!("--object-format={object_format}");
        run_isolated_graph_git(
            &self.root,
            &["init", "--quiet", "--template=", &object_format_arg, target],
        )?;
        run_isolated_graph_git(
            destination,
            &[
                "-c",
                "protocol.file.allow=always",
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-write-commit-graph",
                "--no-recurse-submodules",
                "--depth=1",
                "--",
                source,
                commit,
            ],
        )?;
        run_isolated_graph_git(
            destination,
            &[
                "checkout",
                "--quiet",
                "--no-recurse-submodules",
                "--detach",
                commit,
            ],
        )?;
        for path in [destination.to_path_buf(), destination.join(".git")] {
            let metadata = std::fs::symlink_metadata(&path).map_err(|source| GitError::Spawn {
                args: "inspect isolated graph checkout".into(),
                source,
            })?;
            if !metadata.file_type().is_dir() {
                return Err(invalid(
                    "isolated graph checkout must own ordinary Git metadata",
                ));
            }
        }
        let root = destination
            .canonicalize()
            .map_err(|source| GitError::Spawn {
                args: "canonicalize isolated graph checkout".into(),
                source,
            })?;
        Ok(GitRepo { root })
    }

    /// Switch only this checkout's HEAD to a resolved commit.
    pub(crate) fn switch_detached(&self, commit: &str) -> Result<(), GitError> {
        run_git(&self.root, &["switch", "--quiet", "--detach", commit]).map(|_| ())
    }

    /// Create a detached worktree at `dest` checked out at `commit`.
    pub fn worktree_add_detached(&self, dest: &Path, commit: &str) -> Result<GitRepo, GitError> {
        let _span = crate::phase_telemetry::span("git_worktree_add_detached");
        self.worktree_add_full(dest, None, commit)
    }
}
