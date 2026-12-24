//! The facts recorded beside a map, and why the store fails.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Facts recorded beside the map; `meta.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MainGraphMeta {
    pub schema: u32,
    pub commit: String,
    pub tracking_ref: String,
    pub built_at_ms: i64,
    pub engine_version: String,
    pub files: usize,
    pub parsed_files: usize,
    pub edges: usize,
    pub unresolved_local: usize,
    /// True when the build re-read only the files changed since `base_commit`.
    pub incremental: bool,
    pub base_commit: Option<String>,
    pub files_reparsed: usize,
    /// Consecutive incremental builds since the last full one.
    pub incremental_chain: u32,
    /// When the last full (non-incremental) build in this chain finished.
    pub last_full_build_ms: i64,
    pub phases_ms: BTreeMap<String, u64>,
    /// Parsed files, resolved references and unresolved local references by language.
    pub coverage: BTreeMap<String, LanguageCoverage>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanguageCoverage {
    pub files: usize,
    pub resolved_refs: usize,
    pub unresolved_local_refs: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum MainGraphError {
    #[error("main graph I/O at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("main graph format: {0}")]
    Format(String),
}

pub(super) fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> MainGraphError + '_ {
    move |source| MainGraphError::Io {
        path: path.to_path_buf(),
        source,
    }
}
