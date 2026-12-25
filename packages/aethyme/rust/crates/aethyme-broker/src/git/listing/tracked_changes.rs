//! Tracked changes, stashes and untracked files.

use super::*;

impl GitRepo {
    /// Which kinds of tracked change the checkout holds: `(staged,
    /// unstaged)`, from one porcelain status of tracked files. Status takes
    /// no optional lock (`--no-optional-locks`), so it never rewrites the
    /// index, whose modification time is session activity (`git diff`
    /// refreshes and rewrites it when only stat data changed), and it
    /// compares content wherever stat data alone would disagree.
    pub(crate) fn tracked_change_kinds(&self) -> Result<(bool, bool), GitError> {
        require_trustworthy_porcelain()?;
        let entries = parse_porcelain_entries_z(&run_git_bytes(
            &self.root,
            &[
                "--no-optional-locks",
                "-c",
                "core.fsmonitor=false",
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=no",
                "--ignore-submodules=none",
            ],
        )?)?;
        let staged = entries
            .iter()
            .any(|(status, _)| !matches!(status[0], b' ' | b'?'));
        let unstaged = entries
            .iter()
            .any(|(status, _)| !matches!(status[1], b' ' | b'?'));
        Ok((staged, unstaged))
    }

    /// The subject of every stash entry (`stash list --format=%gs`), such as
    /// `WIP on <branch>: ...` or `On <branch>: ...`.
    pub(crate) fn stash_subjects(&self) -> Result<Vec<String>, GitError> {
        Ok(run_git(&self.root, &["stash", "list", "--format=%gs"])?
            .lines()
            .map(str::to_string)
            .collect())
    }

    /// Whether the working tree holds any untracked file Git does not ignore.
    pub(crate) fn has_untracked_files(&self) -> Result<bool, GitError> {
        let listed = run_git(
            &self.root,
            &[
                "--no-optional-locks",
                "ls-files",
                "--others",
                "--exclude-standard",
                "-z",
            ],
        )?;
        Ok(!listed.trim_matches('\0').is_empty())
    }
}
