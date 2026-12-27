//! Refreshing the last-use time of a cache file.

use super::*;

pub(super) fn load(location: &Path) -> HashMap<String, CachedFile> {
    let Ok(metadata) = std::fs::metadata(location) else {
        return HashMap::new();
    };
    if metadata.len() > MAX_CACHE_BYTES {
        return HashMap::new();
    }
    let Ok(bytes) = std::fs::read(location) else {
        return HashMap::new();
    };
    match bincode::deserialize::<CacheFile>(&bytes) {
        Ok(cache)
            if cache.schema_version == CACHE_SCHEMA_VERSION
                && cache.engine_version == env!("CARGO_PKG_VERSION") =>
        {
            cache.files
        }
        _ => HashMap::new(),
    }
}

// Bincode checks the encoded length before allocating. Use the same
// fixed-width integer layout as bincode::deserialize on the read path.
pub(super) fn encode(cache: &CacheFile, limit: u64) -> std::io::Result<Vec<u8>> {
    use bincode::Options;
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(limit)
        .serialize(cache)
        .map_err(std::io::Error::other)
}

pub(super) fn store(location: &Path, files: HashMap<String, CachedFile>) -> std::io::Result<()> {
    let parent = location
        .parent()
        .ok_or_else(|| std::io::Error::other("cache location has no parent"))?;
    std::fs::create_dir_all(parent)?;
    let cache = CacheFile {
        schema_version: CACHE_SCHEMA_VERSION,
        engine_version: env!("CARGO_PKG_VERSION").into(),
        files,
    };
    let bytes = encode(&cache, MAX_CACHE_BYTES)?;
    let temporary = parent.join(format!(
        ".{}.{}.tmp",
        location
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        std::process::id()
    ));
    std::fs::write(&temporary, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&temporary, location).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })
}

impl Stamp {
    pub fn of(metadata: &std::fs::Metadata) -> Self {
        let mtime_ns = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |duration| duration.as_nanos());
        Stamp {
            mtime_ns,
            size: metadata.len(),
        }
    }
}
