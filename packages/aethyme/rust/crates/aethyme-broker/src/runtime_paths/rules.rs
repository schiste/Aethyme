//! Building and matching runtime path rules.

use super::*;

impl RuntimePathRule {
    pub(super) const fn exact(gitignore_pattern: &'static str) -> Self {
        Self {
            gitignore_pattern,
            kind: RuntimePathKind::Exact,
        }
    }

    pub(super) const fn directory(gitignore_pattern: &'static str) -> Self {
        Self {
            gitignore_pattern,
            kind: RuntimePathKind::Directory,
        }
    }

    pub(super) const fn file_prefix(gitignore_pattern: &'static str) -> Self {
        Self {
            gitignore_pattern,
            kind: RuntimePathKind::FilePrefix,
        }
    }

    pub(super) fn matches(self, path: &str) -> bool {
        match self.kind {
            RuntimePathKind::Exact => {
                path == self.gitignore_pattern
                    || path
                        .strip_prefix(self.gitignore_pattern)
                        .is_some_and(|suffix| suffix.starts_with('/'))
            }
            RuntimePathKind::Directory => path.starts_with(self.gitignore_pattern),
            RuntimePathKind::FilePrefix => {
                let prefix = self
                    .gitignore_pattern
                    .strip_suffix('*')
                    .expect("file-prefix rules end in *");
                path.starts_with(prefix)
            }
        }
    }
}
