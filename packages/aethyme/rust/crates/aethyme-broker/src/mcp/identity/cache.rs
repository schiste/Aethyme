use super::*;

#[derive(Serialize, Deserialize)]
pub(super) struct CachedIdentity {
    pub(super) marker: String,
    pub(super) identity: String,
    pub(super) at_ms: u64,
}

/// [`tree_identity`] through the cache; the flag says whether it was a hit.
pub fn tree_identity_cached(
    path: &Path,
    limits: &Limits,
    cache: Option<&Path>,
) -> Result<(String, bool), String> {
    let marker = cache.and_then(|_| git_marker(path));
    let file = match (cache, &marker) {
        (Some(cache), Some(_)) => {
            let digest = format!("{:x}", Sha256::digest(path.to_string_lossy().as_bytes()));
            Some(cache.join(format!("{}.json", &digest[..32])))
        }
        _ => None,
    };
    if let (Some(file), Some(marker)) = (&file, &marker)
        && let Some(cached) = std::fs::read_to_string(file)
            .ok()
            .and_then(|text| serde_json::from_str::<CachedIdentity>(&text).ok())
        && cached.marker == *marker
        && super::super::telemetry::now_ms().saturating_sub(cached.at_ms) < CACHE_TTL_MS
    {
        return Ok((cached.identity, true));
    }
    let identity = tree_identity(path, limits)?;
    if let (Some(file), Some(marker)) = (file, marker) {
        crate::warn_unrecorded(
            "cache the MCP source identity",
            write_cache(
                &file,
                &CachedIdentity {
                    marker,
                    identity: identity.clone(),
                    at_ms: super::super::telemetry::now_ms(),
                },
            ),
        );
    }
    Ok((identity, false))
}

pub(super) fn write_cache(file: &Path, cached: &CachedIdentity) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let directory = file
        .parent()
        .ok_or_else(|| std::io::Error::other("no parent"))?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(&serde_json::to_vec(cached).map_err(std::io::Error::other)?)?;
    temporary.persist(file).map_err(|error| error.error)?;
    Ok(())
}
