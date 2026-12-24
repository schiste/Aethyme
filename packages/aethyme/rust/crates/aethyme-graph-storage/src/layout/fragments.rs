//! Where each kind of committed graph file lives.

use std::path::{Path, PathBuf};

use super::{
    AETHYME_DIR, FRAGMENT_EXT, GRAPH_SUBDIR, INDEX_SHARD_EXT, INDEX_SUBDIR, OVERLAYS_SUBDIR,
};

/// Absolute path to a source file's fragment within the repo.
///
/// Example: `repo = "/path/to/repo"`, `source_path = "src/cli.py"`
/// → `/path/to/repo/.aethyme/graph/src/cli.py.bin`.
///
/// The mirror-source-tree layout means a source rename requires a
/// paired fragment rename. The alternative (hash-named flat layout)
/// would make renames free but make the relationship between
/// source and fragment opaque to grep. Mirror-source wins per the
/// design conversation.
pub fn fragment_path(repo_root: &Path, source_path: &str) -> PathBuf {
    let mut p = repo_root.to_path_buf();
    p.push(AETHYME_DIR);
    p.push(GRAPH_SUBDIR);
    p.push(format!("{source_path}.{FRAGMENT_EXT}"));
    p
}

/// Absolute path to a module's index shard within the repo.
///
/// Example: `repo = "/path/to/repo"`, `module = "src.cli"` →
/// `/path/to/repo/.aethyme/graph/_index/src.cli.ndjson`.
///
/// The module name appears literally in the filename; it is NOT
/// escaped. Modules with `/` or other path-meaningful characters
/// in their names are rejected by [`validate_module_name`](super::validate_module_name).
pub fn index_shard_path(repo_root: &Path, module: &str) -> PathBuf {
    let mut p = repo_root.to_path_buf();
    p.push(AETHYME_DIR);
    p.push(GRAPH_SUBDIR);
    p.push(INDEX_SUBDIR);
    p.push(format!("{module}.{INDEX_SHARD_EXT}"));
    p
}

/// Absolute path to an overlay fragment within the repo.
///
/// Example: `repo = "/path/to/repo"`, `kind = "structure"` →
/// `/path/to/repo/.aethyme/graph/_overlays/structure.bin`.
///
/// The `kind` is the overlay's logical name (e.g. `"structure"`,
/// `"configs"`, `"docs"`, `"risks"`, `"areas"`). It must pass
/// [`validate_module_name`](super::validate_module_name) — overlay kinds share the same
/// path-safety rules as module names.
pub fn overlay_path(repo_root: &Path, kind: &str) -> PathBuf {
    let mut p = repo_root.to_path_buf();
    p.push(AETHYME_DIR);
    p.push(GRAPH_SUBDIR);
    p.push(OVERLAYS_SUBDIR);
    p.push(format!("{kind}.{FRAGMENT_EXT}"));
    p
}
