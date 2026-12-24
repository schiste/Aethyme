//! Filesystem layout for committed graph artifacts.
//!
//! Schema doc §5.1:
//!
//! ```text
//! <repo>/
//! ├── .aethyme/
//! │   ├── engine-version           ← plain text, committed
//! │   ├── graph/                   ← committed
//! │   │   ├── <source-path>.bin    ← per-file binary fragment
//! │   │   │                          (mirror source tree)
//! │   │   ├── _index/
//! │   │   │   └── <module>.ndjson  ← per-module index shard
//! │   │   └── _overlays/
//! │   │       └── <kind>.bin       ← non-per-file producer output
//! │   │                              (structure, configs, docs,
//! │   │                              risks, areas, …)
//! │   └── cache/                   ← gitignored, daemon-managed
//! │       └── *.redb
//! ```
//!
//! This module owns the path arithmetic for everything in
//! `.aethyme/graph/` and `.aethyme/engine-version`. The `cache/`
//! subtree is daemon-managed and lives outside this crate.

use std::path::{Path, PathBuf};

mod fragments;
mod validate;
pub use fragments::{fragment_path, index_shard_path, overlay_path};
pub use validate::{InvalidPath, validate_module_name, validate_source_path};

/// Top-level Aethyme directory within a repo.
pub const AETHYME_DIR: &str = ".aethyme";

/// Subdirectory of `AETHYME_DIR` that holds committed graph data.
pub const GRAPH_SUBDIR: &str = "graph";

/// Subdirectory of `GRAPH_SUBDIR` that holds per-module NDJSON
/// index shards. Underscore prefix keeps shards visually grouped
/// when ls-ing `graph/` and prevents collision with any
/// hypothetical source file or directory named `index`.
pub const INDEX_SUBDIR: &str = "_index";

/// Subdirectory of `GRAPH_SUBDIR` that holds non-per-file overlay
/// fragments produced by indexer passes that synthesize repo-level
/// structure rather than parsing one source file (structure,
/// configs, docs, risks, areas, …). Same underscore-prefix
/// convention as [`INDEX_SUBDIR`] for the same reasons: visual
/// grouping plus collision guard against any hypothetical source
/// directory literally named `overlays`. Per-kind payloads live in
/// `<kind>.bin` files; see [`overlay_path`] and the
/// [`overlay`](crate::overlay) module.
pub const OVERLAYS_SUBDIR: &str = "_overlays";

/// File extension for per-file binary fragments.
pub const FRAGMENT_EXT: &str = "bin";

/// File extension for per-module NDJSON index shards.
pub const INDEX_SHARD_EXT: &str = "ndjson";

/// Plain-text file pinning the engine version. Required for the
/// CI verify step: a fragment written by engine v1 must not be
/// trusted as v2-correct without an explicit migration.
pub const ENGINE_VERSION_FILE: &str = "engine-version";

/// Daemon's gitignored cache subdir. The storage crate doesn't
/// touch it but the constant is exported here so engine consumers
/// can keep the layout coherent.
pub const CACHE_SUBDIR: &str = "cache";

/// Absolute path to the engine-version pin file.
pub fn engine_version_path(repo_root: &Path) -> PathBuf {
    let mut p = repo_root.to_path_buf();
    p.push(AETHYME_DIR);
    p.push(ENGINE_VERSION_FILE);
    p
}

/// Absolute path to the daemon's gitignored cache directory.
pub fn cache_dir(repo_root: &Path) -> PathBuf {
    let mut p = repo_root.to_path_buf();
    p.push(AETHYME_DIR);
    p.push(CACHE_SUBDIR);
    p
}
