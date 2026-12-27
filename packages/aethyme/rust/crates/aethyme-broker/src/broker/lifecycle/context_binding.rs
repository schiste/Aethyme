//! Binding a storage context to one repository.

use super::*;

impl BrokerStorageContext {
    pub(super) fn bind_repository(&mut self, repo: &GitRepo) -> Result<(), BrokerOpError> {
        self.ensure_valid()?;
        let repository_root = std::fs::canonicalize(repo.root()).map_err(|source| {
            BrokerOpError::InvalidStorageContext {
                reason: format!(
                    "cannot canonicalize repository root {}: {source}",
                    repo.root().display()
                )
                .into_boxed_str(),
            }
        })?;
        let git_common_dir = repo.git_common_dir()?;
        let git_common_dir = std::fs::canonicalize(&git_common_dir).map_err(|source| {
            BrokerOpError::InvalidStorageContext {
                reason: format!(
                    "cannot canonicalize Git common directory {}: {source}",
                    git_common_dir.display()
                )
                .into_boxed_str(),
            }
        })?;
        Self::bind_identity_path(
            &mut self.repository_root,
            repository_root,
            "repository root",
        )?;
        Self::bind_identity_path(
            &mut self.git_common_dir,
            git_common_dir,
            "Git common directory",
        )
    }

    fn bind_identity_path(
        slot: &mut Option<PathBuf>,
        actual: PathBuf,
        label: &str,
    ) -> Result<(), BrokerOpError> {
        if let Some(expected) = slot {
            if expected != &actual {
                return Err(BrokerOpError::InvalidStorageContext {
                    reason: format!(
                        "child storage context is bound to a different {label}: {}",
                        expected.display()
                    )
                    .into_boxed_str(),
                });
            }
        } else {
            *slot = Some(actual);
        }
        Ok(())
    }

    pub(crate) fn repository_binding_refusal(
        &self,
        main_root: &Path,
        git_common_dir: Option<&Path>,
    ) -> Option<String> {
        if let Some(reason) = &self.capture_error {
            return Some(format!(
                "captured broker storage context is invalid: {reason}"
            ));
        }
        if self.repository_root.is_none() && self.git_common_dir.is_none() {
            return None;
        }
        let (Some(expected_root), Some(expected_common)) = (
            self.repository_root.as_deref(),
            self.git_common_dir.as_deref(),
        ) else {
            return Some(
                "captured broker storage context has an incomplete repository identity binding"
                    .into(),
            );
        };
        let actual_root = match std::fs::canonicalize(main_root) {
            Ok(root) => root,
            Err(error) => {
                return Some(format!(
                    "cannot verify captured storage context repository root {}: {error}",
                    main_root.display()
                ));
            }
        };
        let expected_root = match std::fs::canonicalize(expected_root) {
            Ok(root) => root,
            Err(error) => {
                return Some(format!(
                    "cannot verify captured storage context repository root {}: {error}",
                    expected_root.display()
                ));
            }
        };
        if expected_root != actual_root {
            return Some(format!(
                "captured broker storage context is bound to a different repository root: {}",
                expected_root.display()
            ));
        }
        let actual_common = match git_common_dir.map(Path::to_path_buf) {
            Some(path) => path,
            None => match GitRepo::discover(main_root).and_then(|repo| repo.git_common_dir()) {
                Ok(path) => path,
                Err(error) => {
                    return Some(format!(
                        "cannot verify captured storage context Git common directory: {error}"
                    ));
                }
            },
        };
        let actual_common = match std::fs::canonicalize(&actual_common) {
            Ok(path) => path,
            Err(error) => {
                return Some(format!(
                    "cannot verify captured storage context Git common directory {}: {error}",
                    actual_common.display()
                ));
            }
        };
        let expected_common = match std::fs::canonicalize(expected_common) {
            Ok(path) => path,
            Err(error) => {
                return Some(format!(
                    "cannot verify captured storage context Git common directory {}: {error}",
                    expected_common.display()
                ));
            }
        };
        if expected_common != actual_common {
            return Some(format!(
                "captured broker storage context is bound to a different Git common directory: {}",
                expected_common.display()
            ));
        }
        None
    }
}
