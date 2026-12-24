//! Check the stored binding identity.

use super::*;

pub(super) fn validate_binding_identity(
    binding: &RepositoryWorktreeBinding,
    base: &IdentityBase,
) -> Result<VerifiedRepositoryIdentity, BrokerError> {
    if binding.repository_root.as_deref() != Some(base.repository_root.as_path())
        || binding.git_common_dir.as_deref() != Some(base.git_common_dir.as_path())
        || binding.repository_key.as_deref() != Some(base.repository_key.as_str())
        || binding.broker_db_path.as_deref() != Some(base.broker_db_path.as_path())
    {
        return Err(refusal(
            "database repository identity does not match this checkout",
        ));
    }
    match (
        binding.origin,
        binding.state,
        binding.bootstrap_nonce.as_deref(),
    ) {
        (
            Some(RepositoryWorktreeBindingOrigin::Fresh),
            RepositoryWorktreeBindingState::FreshUnbound
            | RepositoryWorktreeBindingState::FreshReserved
            | RepositoryWorktreeBindingState::Bound
            | RepositoryWorktreeBindingState::RecoveryRequired,
            Some(nonce),
        ) if nonce.len() == 64
            && nonce
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()) =>
        {
            Ok(VerifiedRepositoryIdentity {
                origin: RepositoryWorktreeBindingOrigin::Fresh,
                state: binding.state,
                repository_root: base.repository_root.clone(),
                git_common_dir: base.git_common_dir.clone(),
                repository_key: base.repository_key.clone(),
                broker_db_path: base.broker_db_path.clone(),
                bootstrap_nonce: Some(nonce.to_owned()),
            })
        }
        (
            Some(RepositoryWorktreeBindingOrigin::Legacy),
            RepositoryWorktreeBindingState::Bound,
            None,
        ) => Ok(VerifiedRepositoryIdentity {
            origin: RepositoryWorktreeBindingOrigin::Legacy,
            state: RepositoryWorktreeBindingState::Bound,
            repository_root: base.repository_root.clone(),
            git_common_dir: base.git_common_dir.clone(),
            repository_key: base.repository_key.clone(),
            broker_db_path: base.broker_db_path.clone(),
            bootstrap_nonce: None,
        }),
        (Some(RepositoryWorktreeBindingOrigin::Fresh), _, _) => Err(refusal(
            "fresh repository binding has an invalid state or bootstrap nonce",
        )),
        (Some(RepositoryWorktreeBindingOrigin::Legacy), _, _) => Err(refusal(
            "legacy repository identity is valid only after an explicit bound transition",
        )),
        (None, _, _) => Err(refusal("database repository identity has no origin")),
    }
}
