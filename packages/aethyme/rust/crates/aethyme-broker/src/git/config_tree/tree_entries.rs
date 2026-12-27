//! The configuration entries of a commit's tree.

use super::*;

impl GitRepo {
    pub(super) fn config_tree_entries_at_commit_checked(
        &self,
        commit: &str,
        paths: &[String],
    ) -> Result<BTreeMap<String, String>, GitError> {
        Self::require_literal_config_paths(paths)?;
        let program = ProgramRead { root: &self.root };
        crate::git_read::answer(
            &self.root,
            ReadKind::ConfigTreeEntries,
            |git| git.config_tree_entries(commit, paths),
            || program.config_tree_entries(commit, paths),
        )
    }

    /// Configuration paths must be repository-relative and free of pathspec
    /// magic, whoever answers the tree query.
    fn require_literal_config_paths(paths: &[String]) -> Result<(), GitError> {
        for path in paths {
            let path_value = Path::new(path);
            if path_value.is_absolute()
                || path_value.components().any(|component| {
                    matches!(
                        component,
                        std::path::Component::ParentDir | std::path::Component::Prefix(_)
                    )
                })
                || path.contains(':')
                || path.contains('\\')
            {
                return Err(GitError::Git {
                    args: "ls-tree <commit> -- <path>".into(),
                    stderr:
                        "file path must be repository-relative and cannot contain pathspec magic"
                            .into(),
                });
            }
        }
        Ok(())
    }

    /// [`Self::config_tree_entries_at_commit_checked`] answered by Git alone.
    pub(in super::super) fn config_tree_entries_program(
        &self,
        commit: &str,
        paths: &[String],
    ) -> Result<BTreeMap<String, String>, GitError> {
        Self::require_literal_config_paths(paths)?;
        let mut owned_args = vec![
            "ls-tree".to_string(),
            "-z".to_string(),
            "--full-tree".to_string(),
            commit.to_string(),
            "--".to_string(),
        ];
        // Config stems may contain portable glob characters such as
        // brackets. Keep each candidate literal so the tree query cannot
        // match a neighboring path by Git pathspec rules.
        owned_args.extend(paths.iter().map(|path| format!(":(literal){path}")));
        let args = owned_args.iter().map(String::as_str).collect::<Vec<_>>();
        let output = self.run_git_output_limited(&args, 64 * 1024)?;
        let records = Self::strict_config_tree_records(&output.stdout, &args)?;

        let mut objects = BTreeMap::new();
        for record in records {
            let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
                return Err(GitError::UntrustedOutput {
                    detail: format!("git {} returned a malformed tree entry", args.join(" ")),
                });
            };
            let metadata = &record[..tab];
            let recorded_path = &record[tab + 1..];
            let fields = metadata.split(|byte| *byte == b' ').collect::<Vec<_>>();
            if fields.len() != 3 {
                return Err(GitError::UntrustedOutput {
                    detail: format!("git {} returned an unexpected tree entry", args.join(" ")),
                });
            }
            let Some(path) = paths.iter().find(|path| path.as_bytes() == recorded_path) else {
                return Err(GitError::UntrustedOutput {
                    detail: format!(
                        "git {} returned an unexpected configuration path",
                        args.join(" ")
                    ),
                });
            };
            let regular_mode = fields[0] == b"100644" || fields[0] == b"100755";
            if !regular_mode || fields[1] != b"blob" {
                return Err(GitError::UntrustedOutput {
                    detail: format!("committed configuration path {path:?} is not a regular file"),
                });
            }
            let object = std::str::from_utf8(fields[2]).map_err(|_| GitError::UntrustedOutput {
                detail: "git ls-tree returned a non-UTF-8 object id".into(),
            })?;
            if objects.insert(path.clone(), object.to_string()).is_some() {
                return Err(GitError::UntrustedOutput {
                    detail: format!(
                        "git {} returned a duplicate configuration path",
                        args.join(" ")
                    ),
                });
            }
        }
        Ok(objects)
    }

    pub(in super::super) fn strict_config_tree_records<'a>(
        stdout: &'a [u8],
        args: &[&str],
    ) -> Result<Vec<&'a [u8]>, GitError> {
        if stdout.is_empty() {
            return Ok(Vec::new());
        }
        if stdout.last() != Some(&0) {
            return Err(GitError::UntrustedOutput {
                detail: format!("git {} returned an unterminated tree entry", args.join(" ")),
            });
        }

        // Consume exactly one framing NUL. Any remaining empty record indicates
        // malformed nonempty output, not an absent configuration path.
        let records = stdout[..stdout.len() - 1]
            .split(|byte| *byte == 0)
            .collect::<Vec<_>>();
        if records.iter().any(|record| record.is_empty()) {
            return Err(GitError::UntrustedOutput {
                detail: format!("git {} returned an empty tree entry", args.join(" ")),
            });
        }
        Ok(records)
    }
}
