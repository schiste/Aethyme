//! Where a repository's generations live on this host.

use std::path::PathBuf;

use super::{MAIN_GRAPH_DIR_ENV, MAIN_GRAPHS_DIR};

/// The host cache base, as `GraphStoreArtifactCache::for_environment` finds it.
pub fn host_cache_base() -> Option<PathBuf> {
    std::env::var_os("AETHYME_HOST_CACHE_DIR")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("XDG_CACHE_HOME")
                .filter(|path| !path.is_empty())
                .map(|path| PathBuf::from(path).join("aethyme"))
        })
        .or_else(|| {
            let home = PathBuf::from(std::env::var_os("HOME")?);
            Some(if cfg!(target_os = "macos") {
                home.join("Library/Caches/Aethyme")
            } else {
                home.join(".cache/aethyme")
            })
        })
}

/// `<host cache>/main-graphs/<uuid>/`, or `<AETHYME_MAIN_GRAPH_DIR>/<uuid>/`
/// when the override is set. Either way the directory belongs to one
/// repository alone, so cleanup inside it never reaches another repository's.
pub fn main_graph_root(repository_uuid: &str) -> Option<PathBuf> {
    if repository_uuid.is_empty()
        || !repository_uuid
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
    {
        return None;
    }
    if let Some(explicit) = std::env::var_os(MAIN_GRAPH_DIR_ENV).filter(|path| !path.is_empty()) {
        return Some(PathBuf::from(explicit).join(repository_uuid));
    }
    Some(
        host_cache_base()?
            .join(MAIN_GRAPHS_DIR)
            .join(repository_uuid),
    )
}
