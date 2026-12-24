//! The verified repository identity.

use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct VerifiedRepositoryIdentity {
    pub(super) origin: RepositoryWorktreeBindingOrigin,
    pub(super) state: RepositoryWorktreeBindingState,
    pub(super) repository_root: PathBuf,
    pub(super) git_common_dir: PathBuf,
    pub(super) repository_key: String,
    pub(super) broker_db_path: PathBuf,
    pub(super) bootstrap_nonce: Option<String>,
}

impl VerifiedRepositoryIdentity {
    fn from_fresh(identity: &RepositoryRootIdentity) -> Self {
        Self {
            origin: RepositoryWorktreeBindingOrigin::Fresh,
            state: RepositoryWorktreeBindingState::FreshUnbound,
            repository_root: identity.repository_root.clone(),
            git_common_dir: identity.git_common_dir.clone(),
            repository_key: identity.repository_key.clone(),
            broker_db_path: identity.broker_db_path.clone(),
            bootstrap_nonce: Some(identity.bootstrap_nonce.clone()),
        }
    }

    pub(super) fn matches_fresh(&self, identity: &RepositoryRootIdentity) -> bool {
        self == &Self::from_fresh(identity)
    }
}
