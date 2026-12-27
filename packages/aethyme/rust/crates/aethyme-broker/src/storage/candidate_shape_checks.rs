//! Whether a preparation candidate has the expected shape.

use super::*;

pub(super) fn validate_preparation_candidate_shape<'a>(
    candidate: &'a StoragePreparationCandidate,
    cache_root: &Path,
) -> Result<(&'a str, bool), String> {
    let (lease_repository, retired) = preparation_cache_repository_identity(&candidate.repository)
        .ok_or_else(|| {
            "preparation-cache repository identity is not a managed lowercase digest".to_string()
        })?;
    let repository_path = cache_root.join(&candidate.repository);
    if retired {
        if !candidate.key.is_empty() || candidate.path != repository_path {
            return Err("retired preparation-cache candidate has an invalid path shape".into());
        }
    } else if !is_preparation_cache_key(&candidate.key)
        || candidate.path.parent() != Some(repository_path.as_path())
        || candidate.path.file_name().and_then(|name| name.to_str()) != Some(candidate.key.as_str())
    {
        return Err(
            "preparation-cache candidate does not match the managed repository/key layout".into(),
        );
    }
    Ok((lease_repository, retired))
}

pub(super) fn is_enrolled_primary_checkout(path: &Path) -> bool {
    aethyme_config::config_exists(&path.join(aethyme_config::CONFIG_DIR), "config")
}
