//! Locks and identities that guard planned removals.

use super::{TemplateMarker, repository_dir, single_path_component, valid_cache_env};

pub(super) fn planned_build_cache_lock(
    candidate: &crate::GcEnvironmentCacheCandidate,
) -> Result<(&str, &str), String> {
    candidate.coordinated_build_lock().ok_or_else(|| {
        let code = if candidate.cache_key.is_none() {
            "environment_cache_lock_key_missing"
        } else {
            "environment_cache_lock_key_invalid"
        };
        format!(
            "{}: {code}: the exact historical build-reader lock cannot be proven; retain the entry, archive an old plan with aethyme broker gc abandon --confirm <digest>, and review a fresh aethyme broker gc plan",
            candidate.path
        )
    })
}

pub(super) fn template_prune_identity(
    entry: &crate::resources::cache_gc_fs::TemplateEntry,
) -> Result<(String, String, TemplateMarker), String> {
    const MAX_TEMPLATE_KEY_BYTES: usize = 4096;
    let marker: TemplateMarker = serde_json::from_slice(&entry.bytes)
        .map_err(|error| format!("template marker is invalid; retained: {error}"))?;
    if marker.key.len() > MAX_TEMPLATE_KEY_BYTES
        || marker.template_destroy.contains('\0')
        || !valid_cache_env(&marker.env, &marker.pass_env)
    {
        return Err("template marker has invalid key, hook, or environment data; retained".into());
    }
    let encoded = marker
        .key
        .strip_prefix("aethyme-env-template:")
        .ok_or_else(|| "template marker has no recognized cache key; retained".to_string())?;
    let (identity, digest) = encoded.rsplit_once(':').ok_or_else(|| {
        "template marker has no full digest in its cache key; retained".to_string()
    })?;
    let (repository, component) = identity
        .rsplit_once(':')
        .ok_or_else(|| "template marker has no repository and component; retained".to_string())?;
    let template_id = digest.get(..16).ok_or_else(|| {
        "template marker cache key has an invalid full digest; retained".to_string()
    })?;
    let lower_hex = |value: &str| {
        value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    };
    if repository.is_empty()
        || component != entry.component
        || !single_path_component(component)
        || repository_dir(repository) != entry.repository
        || digest.len() != 64
        || !lower_hex(digest)
        || marker.template_id != template_id
        || marker.template_id.len() != 16
        || !lower_hex(&marker.template_id)
        || entry.marker_name != format!("{}.json", marker.template_id)
        || entry.path.file_name().and_then(|name| name.to_str()) != Some(entry.marker_name.as_str())
    {
        return Err(
            "template marker path or cache identity does not match its key; retained".into(),
        );
    }
    Ok((repository.to_string(), marker.key.clone(), marker))
}
