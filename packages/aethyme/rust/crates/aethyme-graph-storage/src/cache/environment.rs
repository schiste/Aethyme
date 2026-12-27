//! Where the host cache lives, and when a checkout gets none.

use std::path::{Path, PathBuf};

use super::{GRAPH_STORE_CACHE_SCHEMA_VERSION, GraphStoreArtifactCache};

impl GraphStoreArtifactCache {
    pub fn for_environment(repo_root: &Path) -> Option<Self> {
        let explicit = std::env::var_os("AETHYME_HOST_CACHE_DIR").filter(|path| !path.is_empty());
        if explicit.is_none() && path_is_ephemeral(repo_root) {
            return None;
        }
        let base = explicit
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
            })?;
        Some(Self::new(
            base.join("graph-stores")
                .join(format!("v{GRAPH_STORE_CACHE_SCHEMA_VERSION}")),
        ))
    }

    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }
}

fn path_is_ephemeral(path: &Path) -> bool {
    let temp = std::env::temp_dir();
    let temp = std::fs::canonicalize(&temp).unwrap_or(temp);
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    path.starts_with(temp)
}
