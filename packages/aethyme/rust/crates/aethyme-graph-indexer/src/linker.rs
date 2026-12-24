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
//! - Not a cross-language resolver. An import or call is only ever
//!   bound within the importer's language: `util.py` and `util.ts`
//!   share a module name and nothing else. When cross-language work
//!   lands it will set the schema's `Edge.language_boundary` flag via
//!   the existing `with_language_boundary(BindingKind)` builder.
//!
//! ## Resolution policy
//!
//! For each placeholder, look at every incoming edge (in the same
//! fragment — placeholders are local artifacts of the importing
//! file). An import is resolved by the rules of its language, never by
//! its name alone, so one that names something outside the repository
//! stays unresolved:
//!
//! - Python: `a.b` is looked up from the directory above the importer's
//!   package, then the project roots around it, then another project's
//!   package or `src`/`lib` tree when only one has it. A file's own
//!   relative import is left unresolved.
//! - Rust: the path is walked through the module tree (`mod`,
//!   `Cargo.toml`), with Cargo's default file layout as the fallback
//!   for `crate::` paths.
//! - PHP: the symbol must be declared in the namespace the `use` names.
//! - TypeScript and JavaScript: relative specifiers only.
//!
//! A name a Python or Rust module imports from elsewhere is followed to
//! where it is defined (re-exports, including `*`).
//!
//! For `Calls` edges: first reuse exact local import bindings
//! (`from util import helper as h; h()`), then receiver-qualified
//! targets whose receiver is itself a resolved local import binding
//! (`import util; util.helper()`), then bare calls to a definition in
//! the same file. There is no repository-wide name lookup: it confuses
//! callback parameters and locals with unrelated symbols.
//!
//! If nothing is found, or two candidates are equally good, the edge
//! keeps pointing at the placeholder. Ties are never broken by order.
//! A missing edge is not proof of no caller.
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
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

use crate::import_map::RustPaths;

mod bindings;
mod calls;
mod index;
mod link;
mod php;
mod python;
mod python_roots;
mod records;
mod reexports;
mod resolve;
mod rust;
mod script;
mod specifiers;

use bindings::call_module_from_import_binding;
use bindings::local_import_bindings;
use bindings::unique_import_binding;
pub use link::link_repo;
pub use link::link_repo_path;
pub use link::link_with_store;
use php::PhpNamespaces;
use python::module_of;
use python_roots::PythonRoots;
use records::is_call_target_kind;
use records::is_namespace_target_kind;
use records::symbol_record_to_resolved;
pub(crate) use records::synthesize_module_name;
use reexports::unique;
use specifiers::Language;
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
    /// Milliseconds spent reading sources and manifests to build the path
    /// models imports are resolved with.
    pub source_model_ms: u64,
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
    /// All records grouped by `symbol`: the candidates a PHP `use` is
    /// chosen from, by declared namespace.
    by_name: HashMap<String, Vec<ResolvedRecord>>,
    /// All records grouped by `(module, symbol)`. A module name is shared
    /// by files that differ only in extension, so readers filter by file.
    by_module_and_name: HashMap<(String, String), Vec<ResolvedRecord>>,
    /// Source path to its file-level node (for whole-module imports).
    files: HashMap<String, ResolvedRecord>,
    /// The imports each file declares, which carry its re-exports.
    imports: HashMap<String, Vec<FileImport>>,
    python: PythonRoots,
    php: PhpNamespaces,
    /// Built only when a Rust file imports something.
    rust: Option<RustPaths>,
    source_model_ms: u64,
}

/// One import as a file declares it.
#[derive(Debug, Clone)]
struct FileImport {
    binding: String,
    path: String,
    is_namespace: bool,
    is_named: bool,
}

/// The `(file, name)` pairs already followed through re-exports.
type Seen = HashSet<(String, String)>;

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}

fn join(directory: &str, rest: &str) -> String {
    match (directory.is_empty(), rest.is_empty()) {
        (true, _) => rest.to_string(),
        (_, true) => directory.to_string(),
        _ => format!("{directory}/{rest}"),
    }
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
