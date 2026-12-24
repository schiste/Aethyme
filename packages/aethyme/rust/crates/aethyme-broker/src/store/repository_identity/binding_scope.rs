//! Capture the repository scope a binding belongs to.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RepositoryBindingScope {
    pub repository_root: PathBuf,
    pub git_common_dir: PathBuf,
    pub repository_key: String,
    pub broker_db_path: PathBuf,
    pub repository_uuid: Option<String>,
}

impl RepositoryBindingScope {
    pub(crate) fn capture(
        repository_root: &Path,
        broker_db_path: &Path,
    ) -> Result<Self, BrokerError> {
        Self::capture_with_recovery_prefix_policy(repository_root, broker_db_path, false)
    }

    /// Capture identity for explicit worktree-root recovery plans and applies.
    /// Recognized marker publication prefixes are validated without repair and
    /// represented as an uncommitted UUID until a confirmed apply settles them.
    /// Ordinary and read-only opens must continue to use `capture`.
    pub(crate) fn capture_for_explicit_recovery(
        repository_root: &Path,
        broker_db_path: &Path,
    ) -> Result<Self, BrokerError> {
        Self::capture_with_recovery_prefix_policy(repository_root, broker_db_path, true)
    }

    fn capture_with_recovery_prefix_policy(
        repository_root: &Path,
        broker_db_path: &Path,
        allow_recovery_prefix: bool,
    ) -> Result<Self, BrokerError> {
        let repository_root =
            fs::canonicalize(repository_root).map_err(|source| BrokerError::Io {
                path: repository_root.to_path_buf(),
                source,
            })?;
        let repo = crate::git::GitRepo::discover(&repository_root).map_err(|error| {
            refusal(format!(
                "could not capture repository Git identity: {error}"
            ))
        })?;
        let main_root = fs::canonicalize(repo.main_root().map_err(|error| {
            refusal(format!("could not resolve main repository root: {error}"))
        })?)
        .map_err(|source| BrokerError::Io {
            path: repository_root.clone(),
            source,
        })?;
        let git_common_dir = fs::canonicalize(repo.git_common_dir().map_err(|error| {
            refusal(format!("could not capture Git common directory: {error}"))
        })?)
        .map_err(|source| BrokerError::Io {
            path: main_root.clone(),
            source,
        })?;
        Self::from_resolved(
            main_root,
            git_common_dir,
            broker_db_path,
            allow_recovery_prefix,
        )
    }

    pub(in super::super) fn from_resolved(
        main_root: PathBuf,
        git_common_dir: PathBuf,
        broker_db_path: &Path,
        allow_recovery_prefix: bool,
    ) -> Result<Self, BrokerError> {
        let repository_key = crate::host_state::repository_key(&main_root, Some(&git_common_dir));
        let repository_uuid = if allow_recovery_prefix {
            read_repository_uuid_marker_for_explicit_recovery(&git_common_dir)?
        } else {
            read_repository_uuid_marker(&git_common_dir)?
        };
        Ok(Self {
            repository_root: main_root,
            git_common_dir,
            repository_key,
            broker_db_path: absolute_path(broker_db_path)?,
            repository_uuid,
        })
    }
}
