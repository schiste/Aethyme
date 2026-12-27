//! The repository configuration recorded at a commit.

use super::*;

impl GitRepo {
    /// Read one repository-relative UTF-8 file from an exact commit without
    /// checking it out or mutating refs, indexes, or worktree state.
    /// The `.aethyme/<stem>` configuration committed at `commit`, in whichever
    /// format it was written (#1223). Two format twins committed together is
    /// [`GitError::Config`], never a silent preference.
    pub fn config_at_commit(
        &self,
        commit: &str,
        stem: &str,
    ) -> Result<Option<aethyme_config::ConfigText>, GitError> {
        aethyme_config::read_config_text_with(aethyme_config::CONFIG_DIR, stem, |relpath| {
            self.file_at_commit(commit, relpath)
        })
    }

    /// [`Self::config_at_commit`] for policy reads. A missing tree entry is
    /// distinct from a Git read failure, so callers cannot silently fall back
    /// to working-copy policy when the committed tree could not be inspected.
    /// Read configuration from a commit OID that was already resolved and
    /// verified by the caller. All format twins are checked in one tree
    /// inspection so a strict policy read does not launch one Git process per
    /// extension.
    pub(crate) fn config_at_resolved_commit_checked(
        &self,
        commit: &str,
        stem: &str,
    ) -> Result<Option<aethyme_config::ConfigText>, GitError> {
        let candidate_paths = aethyme_config::candidate_relpaths(stem);
        let mut loaded: Option<BTreeMap<String, String>> = None;
        aethyme_config::read_config_text_with(aethyme_config::CONFIG_DIR, stem, |relpath| {
            if loaded.is_none() {
                let objects =
                    self.config_tree_entries_at_commit_checked(commit, &candidate_paths)?;
                let present_paths = candidate_paths
                    .iter()
                    .filter(|path| objects.contains_key(*path))
                    .cloned()
                    .collect::<Vec<_>>();
                if present_paths.len() > 1 {
                    return Err(aethyme_config::ConfigSourceError::Ambiguous {
                        stem: stem.to_string(),
                        paths: present_paths.into_iter().map(PathBuf::from).collect(),
                    }
                    .into());
                }
                let files = if let Some(path) = present_paths.first() {
                    let object = objects.get(path).ok_or_else(|| GitError::UntrustedOutput {
                        detail: format!(
                            "git ls-tree omitted the selected configuration path {path:?}"
                        ),
                    })?;
                    BTreeMap::from([(path.clone(), self.config_blob_checked(object, path)?)])
                } else {
                    BTreeMap::new()
                };
                loaded = Some(files);
            }
            Ok(loaded
                .as_ref()
                .and_then(|files| files.get(relpath))
                .cloned())
        })
    }

    /// [`Self::config_at_commit`] as TOML text: a TOML file byte-for-byte, a
    /// YAML file validated and rendered from the same value.
    pub fn config_toml_at_commit(
        &self,
        commit: &str,
        stem: &str,
    ) -> Result<Option<String>, GitError> {
        match self.config_at_commit(commit, stem)? {
            Some(text) => Ok(Some(text.toml_text()?.into_owned())),
            None => Ok(None),
        }
    }

    pub fn file_at_commit(&self, commit: &str, path: &str) -> Result<Option<String>, GitError> {
        let path_value = Path::new(path);
        if path_value.is_absolute()
            || path_value.components().any(|component| {
                matches!(
                    component,
                    std::path::Component::ParentDir | std::path::Component::Prefix(_)
                )
            })
            || path.contains(':')
        {
            return Err(GitError::Git {
                args: "show <commit>:<path>".into(),
                stderr: "file path must be repository-relative and cannot contain ':'".into(),
            });
        }
        let Some(exact) = self.resolve_ref(commit) else {
            return Ok(None);
        };
        let program = ProgramRead { root: &self.root };
        crate::git_read::answer(
            &self.root,
            ReadKind::FileAtRevision,
            |git| git.file_at_revision(&exact, path),
            || program.file_at_revision(&exact, path),
        )
    }
}
