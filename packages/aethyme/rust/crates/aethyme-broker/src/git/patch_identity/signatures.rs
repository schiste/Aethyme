//! Narrowing candidates by the paths they change.

use super::*;

impl GitRepo {
    /// The commits of two sides whose patch ids can decide patch equivalence
    /// between them: those with a parent whose changed-path set also occurs
    /// on the opposite side.
    ///
    /// A verbatim patch id covers each file header, so two commits with the
    /// same id change the same paths. A commit whose path set occurs on one
    /// side only therefore has no equivalent, and rendering its patch proves
    /// nothing. The default branch usually gained hundreds of commits since a
    /// session forked and almost none share a path set with the session's
    /// few, so this replaces a patch stream over all of that history with one
    /// path listing. Measured on 2026-11-11 over 2,426 default-branch
    /// commits: 13.8 s to hash every patch, 1.0 s to list the paths.
    ///
    /// Narrowing can only withhold an equivalence, never invent one, and a
    /// listing that is unavailable falls back to every commit.
    pub(crate) fn commits_sharing_changed_paths(
        &self,
        left: &[(String, bool)],
        right: &[(String, bool)],
        cache: &mut PatchIdCache,
    ) -> Result<Vec<String>, GitError> {
        let with_parent = |side: &[(String, bool)]| {
            side.iter()
                .filter(|(_, has_parent)| *has_parent)
                .map(|(commit, _)| commit.clone())
                .collect::<Vec<_>>()
        };
        let (left, right) = (with_parent(left), with_parent(right));
        let every_commit = || left.iter().chain(&right).cloned().collect::<Vec<_>>();
        if left.is_empty() || right.is_empty() {
            return Ok(Vec::new());
        }
        let Some(signatures) = self.cached_changed_path_signatures(&every_commit(), cache)? else {
            return Ok(every_commit());
        };
        let on_side = |side: &[String]| {
            side.iter()
                .filter_map(|commit| signatures.get(commit))
                .collect::<std::collections::HashSet<_>>()
        };
        let (left_signatures, right_signatures) = (on_side(&left), on_side(&right));
        Ok(left
            .iter()
            .chain(&right)
            .filter(|commit| {
                signatures.get(*commit).is_some_and(|signature| {
                    left_signatures.contains(signature) && right_signatures.contains(signature)
                })
            })
            .cloned()
            .collect())
    }

    /// Changed-path signatures for `commits`, or `None` when the listing is
    /// too large to hold or does not answer for every commit.
    fn cached_changed_path_signatures(
        &self,
        commits: &[String],
        cache: &mut PatchIdCache,
    ) -> Result<Option<BTreeMap<String, ChangedPathSignature>>, GitError> {
        let key = |commit: &String| (self.root.clone(), commit.clone());
        let missing = commits
            .iter()
            .filter(|commit| !cache.changed_paths.contains_key(&key(commit)))
            .cloned()
            .collect::<Vec<_>>();
        let Some(fresh) = self.changed_path_signatures(&missing)? else {
            return Ok(None);
        };
        let mut result = BTreeMap::new();
        for commit in commits {
            let signature = match cache.changed_paths.get(&key(commit)) {
                Some(signature) => {
                    #[cfg(test)]
                    {
                        cache.hits += 1;
                    }
                    *signature
                }
                None => {
                    let Some(signature) = fresh.get(commit) else {
                        return Ok(None);
                    };
                    if cache.changed_paths.len() < MAX_PATCH_ID_CACHE_ENTRIES {
                        cache.changed_paths.insert(key(commit), *signature);
                    }
                    *signature
                }
            };
            result.insert(commit.clone(), signature);
        }
        Ok(Some(result))
    }

    /// One `git log --name-only` over `commits`, digested per commit. `None`
    /// when the listing exceeds the batch output limit.
    fn changed_path_signatures(
        &self,
        commits: &[String],
    ) -> Result<Option<BTreeMap<String, ChangedPathSignature>>, GitError> {
        use sha2::Digest as _;
        let mut signatures = BTreeMap::new();
        if commits.is_empty() {
            return Ok(Some(signatures));
        }
        let Some(stdout) =
            self.run_git_with_stdin_within_output_limit(&changed_path_log_args(), commits)?
        else {
            return Ok(None);
        };
        for record in stdout.split(|byte| *byte == 0).skip(1) {
            let (commit, paths) = match record.iter().position(|byte| *byte == b'\n') {
                Some(end) => (&record[..end], &record[end..]),
                None => (record, &[][..]),
            };
            // Surrounding blank lines vary with a commit's position in the
            // listing; the path lines between them do not.
            signatures.insert(
                String::from_utf8_lossy(commit).into_owned(),
                sha2::Sha256::digest(paths.trim_ascii()).into(),
            );
        }
        Ok(Some(signatures))
    }
}
