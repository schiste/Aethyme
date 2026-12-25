//! The two sides of a cherry comparison.

use super::*;

/// Which side of a symmetric `left...right` range [`GitRepo::cherry_marked`]
/// lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CherrySide {
    Left,
    Right,
}

/// Both side-specific patch-equivalence results for one symmetric range.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PairedCherryMarks {
    /// Commits unique to the left side, newest first.
    pub(crate) left_only: Vec<(String, bool)>,
    /// Commits unique to the right side, newest first.
    pub(crate) right_only: Vec<(String, bool)>,
}

impl GitRepo {
    pub(in super::super) fn cherry_side_commits(
        &self,
        range: &str,
        only: &str,
    ) -> Result<Vec<(String, bool)>, GitError> {
        Ok(run_git(
            &self.root,
            &["rev-list", "--no-merges", "--parents", only, range],
        )?
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let commit = fields.next()?.to_string();
            Some((commit, fields.next().is_some()))
        })
        .collect())
    }

    /// Commits on one side of `left...right` with whether a patch-equivalent
    /// commit exists on the other side, newest first. Merges are excluded on
    /// both sides, as `--cherry-mark` does. Equivalence is decided with
    /// `git patch-id --verbatim` rather than `--cherry-mark`, whose internal patch ids
    /// ignore whitespace: a commit that differs only in whitespace is not
    /// equivalent. A root commit, or one whose diff is empty, has no patch id
    /// and is never equivalent.
    pub fn cherry_marked(
        &self,
        left: &str,
        right: &str,
        side: CherrySide,
    ) -> Result<Vec<(String, bool)>, GitError> {
        let (listed, other) = match side {
            CherrySide::Left => ("--left-only", "--right-only"),
            CherrySide::Right => ("--right-only", "--left-only"),
        };
        let range = format!("{left}...{right}");
        let listed = self.cherry_side_commits(&range, listed)?;
        // A merged or fast-forwarded branch has nothing on the asked side.
        // Listing the other side and hashing every patch on it -- every
        // commit the default branch gained since the fork -- would answer a
        // question with no commits to ask it about (#588).
        if listed.is_empty() {
            return Ok(Vec::new());
        }
        let other = self.cherry_side_commits(&range, other)?;
        // No commit can have an equivalent patch on an empty opposite side.
        // In particular, a session directly ahead of integration needs no
        // binary patch stream merely to establish this fact (#892).
        if other.is_empty() {
            return Ok(listed
                .into_iter()
                .map(|(commit, _)| (commit, false))
                .collect());
        }
        let comparable =
            self.commits_sharing_changed_paths(&listed, &other, &mut PatchIdCache::default())?;
        let patch_ids = self.first_parent_patch_ids(&comparable)?;
        let other_ids = other
            .iter()
            .filter_map(|(commit, _)| patch_ids.get(commit))
            .collect::<std::collections::HashSet<_>>();
        Ok(listed
            .into_iter()
            .map(|(commit, _)| {
                let equivalent = patch_ids
                    .get(&commit)
                    .is_some_and(|patch| other_ids.contains(patch));
                (commit, equivalent)
            })
            .collect())
    }
}
