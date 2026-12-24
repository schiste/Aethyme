//! Linker pass (Phase 4.5): resolve `UnresolvedSymbol` placeholders
//! to concrete `NodeId`s by consulting the global symbol index.
//!
//! ## How this fits into the pipeline
//!
//! Phase 4.4 added stage 1 of cross-file edge resolution: each
//! language indexer emits one `UnresolvedSymbol` placeholder per
//! imported name, plus an `Imports` edge from the importing file to
//! the placeholder. Call-capable indexers can also emit `Calls`
//! edges to placeholders. The placeholder is a dead-end until this
//! module walks every fragment on disk, looks up each placeholder
//! against the global symbol index, and rewrites supported edge
//! targets to point at real concrete nodes when a unique resolution
//! exists.
//!
//! ## What it is NOT
//!
//! - Not a name-binding pass. Python-level semantics like `from a
//!   import x; x = y; x()` would need full scope analysis. The
//!   linker resolves calls through import bindings and same-module
//!   symbols only when those facts are unambiguous.
//! - Not a type-resolution pass. We resolve to whatever the global
//!   index says exists — the only consumer hint we use is the
//!   placeholder's `expected_kind` (`Some(Module)` for plain
//!   `import X`).
//! - Not a cross-language resolver. Today we match by name across
//!   all languages, but most cross-language imports (e.g. a TS file
//!   "importing" a Rust crate via WASM bindings) won't have
//!   symmetric SymbolRecord shapes anyway. When that work lands it
//!   will set the schema's `Edge.language_boundary` flag via the
//!   existing `with_language_boundary(BindingKind)` builder.
//!
//! ## Resolution policy
//!
//! For each placeholder, look at every incoming edge (in the same
//! fragment — placeholders are local artifacts of the importing
//! file). For each supported edge:
//!
//! 1. If the edge says `is_namespace=true` (whole-module import):
//!    look up the import_path as a module — match a SymbolRecord
//!    whose module name equals `import_path` and kind is `Module`,
//!    or (fallback) whose synthesized module is a *file-level* node
//!    matching the path. The first non-ambiguous hit wins.
//! 2. If the edge says `is_named=true`:
//!    split `import_path` on the last `.` into `(module_part,
//!    symbol_part)`. Look up symbol_part in module_part's shard
//!    first (fast). If exactly one match, resolve.
//! 3. For `Calls` edges: first reuse exact local import bindings
//!    (`from util import helper as h; h()`), then receiver-qualified
//!    targets whose receiver is itself a resolved local import
//!    binding (`import util; util.helper()`), then same-module bare
//!    calls. Calls do not use whole-repo name-only fallback because
//!    that can confuse callback parameters or locals with unrelated
//!    symbols.
//! 4. If no resolution is found OR multiple ambiguous candidates
//!    exist, leave the edge pointing at the placeholder. The
//!    placeholder survives.
//!
//! "Multiple ambiguous candidates" is conservative on purpose. A
//! future commit can layer smarter heuristics (longest module-path
//! prefix match, language-of-importer filter) on top without
//! changing the wire format.
//!
//! ## Orphan removal
//!
//! After all edges in a fragment have been considered, any
//! placeholder whose every incoming edge was rewritten is now
//! orphaned (nothing points at it). Orphans are removed from the
//! fragment's node list. Placeholders that retained at least one
//! incoming edge (resolution failed) survive.
//!
//! ## Parallelism + atomicity
//!
//! Linking is naturally parallel: each fragment is rewritten
//! independently. We use rayon over the source-path list. Writes
//! go through `write_fragment`'s atomic-rename so a SIGKILL
//! mid-link can't leave fragments in a torn state.

use crate::context::IndexerContext;
use aethyme_graph_schema::{Edge, EdgeAttributes, EdgeKind, Node, NodeId, NodeKind};
use aethyme_graph_storage::{
    Fragment, FragmentBuildError, FragmentReadError, FragmentStore, FragmentWriteError,
    IndexShardReadError, StoreOpenError, SymbolRecord, write_fragment,
};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

mod bindings;
mod calls;
mod index;
mod link;
mod records;
mod resolve;
mod specifiers;

use bindings::call_module_from_import_binding;
use bindings::local_import_bindings;
use bindings::unique_import_binding;
pub use link::link_repo;
pub use link::link_repo_path;
pub use link::link_with_store;
use records::is_call_target_kind;
use records::is_namespace_target_kind;
use records::symbol_record_to_resolved;
pub(crate) use records::synthesize_module_name;
use specifiers::is_relative_module_specifier;
use specifiers::is_script_source;
use specifiers::normalize_relative_module_path;
use specifiers::split_import_path;

/// Public summary of one `link_repo` invocation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkSummary {
    pub fragments_visited: usize,
    pub fragments_rewritten: usize,
    pub placeholders_seen: usize,
    pub placeholders_resolved: usize,
    pub edges_rewritten: usize,
    pub orphans_removed: usize,
}

// Per-fragment running totals returned from the parallel map and
// aggregated in `link_with_store`.
struct FragmentResolution {
    placeholders_seen: usize,
    placeholders_resolved: usize,
    edges_rewritten: usize,
    orphans_removed: usize,
    was_rewritten: bool,
}

// ─── Global symbol index ─────────────────────────────────────────────
//
// In-memory mirror of every SymbolRecord across the repo's shards.
// Keyed by both `name` (slow path: ambiguity check) and
// `(module, name)` (fast path: precise lookup for from-import
// edges). Built once per linker run.

#[derive(Debug)]
struct GlobalSymbolIndex {
    /// All records grouped by `symbol`. Used when the placeholder
    /// has a name but the linker has no module hint, OR as a
    /// last-resort fallback for `is_namespace` lookups.
    by_name: HashMap<String, Vec<ResolvedRecord>>,
    /// All records grouped by `(module, symbol)`. Used to satisfy
    /// `from M import X` lookups where M is known.
    by_module_and_name: HashMap<(String, String), Vec<ResolvedRecord>>,
    /// Module-name → its file-level node id (for whole-module
    /// `import X` resolution). The module shard stores symbols
    /// *inside* a module; this map points at the file that
    /// realizes the module.
    module_to_file_node: HashMap<String, ResolvedRecord>,
}

#[derive(Debug, Clone)]
struct ResolvedRecord {
    module: String,
    symbol: String,
    /// Kept for future kind-aware resolution heuristics (e.g.
    /// prefer Module over Function when the placeholder's
    /// expected_kind is Module). Currently informational.
    #[allow(dead_code)]
    kind: NodeKind,
    node_id: NodeId,
    /// Source path the record came from. Currently unused at
    /// runtime but invaluable for debugging an ambiguous-match
    /// scenario; preserved so the field remains available for
    /// future tools (e.g. a `--explain-resolution` query CLI).
    #[allow(dead_code)]
    file: String,
}

// ─── Error type ──────────────────────────────────────────────────────

/// Errors from a linker invocation. Granular enough to point at
/// which fragment / module failed.
#[derive(Debug)]
pub enum LinkError {
    WriteGuard(std::io::Error),
    OpenStore(StoreOpenError),
    ReadFragment {
        source_path: String,
        inner: FragmentReadError,
    },
    ReadIndexShard {
        module: String,
        inner: IndexShardReadError,
    },
    RebuildFragment {
        source_path: String,
        inner: FragmentBuildError,
    },
    WriteFragment {
        source_path: String,
        inner: FragmentWriteError,
    },
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WriteGuard(e) => write!(f, "link_repo: {e}"),
            Self::OpenStore(e) => write!(f, "link_repo: open store: {e}"),
            Self::ReadFragment { source_path, inner } => {
                write!(f, "link_repo: read fragment {source_path:?}: {inner}")
            }
            Self::ReadIndexShard { module, inner } => {
                write!(f, "link_repo: read index shard {module:?}: {inner}")
            }
            Self::RebuildFragment { source_path, inner } => {
                write!(f, "link_repo: rebuild fragment {source_path:?}: {inner}")
            }
            Self::WriteFragment { source_path, inner } => {
                write!(f, "link_repo: write fragment {source_path:?}: {inner}")
            }
        }
    }
}

impl std::error::Error for LinkError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_typescript_module_paths_stay_inside_the_repository() {
        assert_eq!(
            normalize_relative_module_path("src/app.ts", "./util"),
            Some("src/util".to_string())
        );
        assert_eq!(
            normalize_relative_module_path("src/app.ts", "../shared/util.js"),
            Some("shared/util.js".to_string())
        );
        assert_eq!(normalize_relative_module_path("app.ts", "../outside"), None);
        assert_eq!(
            normalize_relative_module_path("src/app.ts", "../../outside"),
            None
        );
        assert_eq!(
            normalize_relative_module_path("src/app.ts", "./..\\outside"),
            None
        );
    }

    #[test]
    fn synthesize_module_name_matches_pipeline() {
        // Quick sanity that the local helper matches the pipeline
        // one — they must stay aligned or linker lookups by module
        // diverge from indexer-emitted shard module names.
        assert_eq!(synthesize_module_name("src/cli.py"), "src.cli");
        assert_eq!(synthesize_module_name("a/b/c.rs"), "a.b.c");
        assert_eq!(synthesize_module_name("README.md"), "README");
    }
}
