//! The current cache key.

use super::*;

/// The shared-cache key this checkout would ask for right now, if it declares
/// a shared step at all.
///
/// This is what makes evicting the shared cache a decision rather than a
/// guess. The key is a content hash of the declared inputs, the config and the
/// platform, so an entry is live exactly when some current checkout would
/// recompute its name -- a question with an answer, unlike "has this been
/// touched recently".
///
/// `session_id` reaches the digest only through error messages, so any value
/// produces the same key; zero is passed because no session is asking.
#[cfg(test)]
pub(crate) fn current_cache_key(root: &Path) -> Result<Option<String>, PreparationError> {
    current_cache_key_before(root, None)
}

pub(crate) fn current_cache_key_before(
    root: &Path,
    deadline: Option<Instant>,
) -> Result<Option<String>, PreparationError> {
    let config = match deadline {
        Some(deadline) => load_config_for_cache_liveness(root, deadline)?,
        None => load_config(root)?,
    };
    let Some(config) = config else {
        return Ok(None);
    };
    check_liveness_deadline(deadline)?;
    if !config
        .steps
        .iter()
        .any(|step| step.cache == PreparationCachePolicy::RepositoryShared)
    {
        check_liveness_deadline(deadline)?;
        return Ok(None);
    }
    let source_digest = preparation_source_digest_before(root, &config, 0, deadline)?;
    check_liveness_deadline(deadline)?;
    let digest = hash_text(&source_digest);
    Ok(Some(digest[..12.min(digest.len())].to_string()))
}
