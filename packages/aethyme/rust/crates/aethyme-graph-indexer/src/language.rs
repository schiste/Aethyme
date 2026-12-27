//! `LanguageIndexer` trait and registry.
//!
//! Each language gets its own indexer that consumes a file's content
//! and produces additional nodes + edges to attach to the per-file
//! Fragment. The trait is the seam between the language-agnostic
//! pipeline (commit 3.2) and the per-language AST work (commits
//! 3.3+).

use crate::context::IndexerContext;
use crate::filesystem::IndexedFile;
use aethyme_graph_schema::{Edge, Node};
use std::collections::BTreeMap;
use std::sync::Arc;

mod line_index;
mod lookup;
mod registry;

/// Additional graph payload produced by a language indexer.
///
/// Returned alongside (not replacing) the IndexedFile's top-level
/// File node. The pipeline merges these with the top-level node to
/// build the final per-file Fragment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LanguageIndexResult {
    pub additional_nodes: Vec<Node>,
    pub additional_edges: Vec<Edge>,
}

/// A language-specific indexer.
///
/// Implementations must be `Send + Sync` so the future rayon-based
/// pipeline can dispatch files across cores. The trait stays
/// minimal — content in, nodes + edges out — so future languages
/// (TypeScript, Rust, PHP) plug in without touching the pipeline
/// code.
pub trait LanguageIndexer: Send + Sync {
    /// Canonical language tag this indexer handles (matches the
    /// values from `language_map::infer_language_from_extension`).
    fn language(&self) -> &'static str;

    /// Stable parser identity for coverage consumers.  Implementations that
    /// do not need a more specific label inherit the language name, which is
    /// intentionally a valid parser identity for third-party indexers.
    fn parser(&self) -> &'static str {
        self.language()
    }

    /// Parse `content` and produce additional graph payload to
    /// attach to `indexed_file`'s fragment.
    ///
    /// Implementations should treat a syntax error as a structured
    /// error, not a panic. The caller is responsible for reading
    /// the file from disk (so this trait stays I/O-free and easy
    /// to test).
    fn index_file(
        &self,
        ctx: &IndexerContext,
        indexed_file: &IndexedFile,
        content: &str,
    ) -> Result<LanguageIndexResult, LanguageIndexError>;
}

/// Boxed-trait registry mapping language tag → indexer. BTreeMap
/// rather than HashMap so iteration order is deterministic — not
/// load-bearing yet (registry lookups are by exact key), but it
/// matches the rest of the crate's determinism discipline.
#[derive(Default)]
pub struct LanguageRegistry {
    indexers: BTreeMap<&'static str, Arc<dyn LanguageIndexer>>,
}

#[derive(Debug)]
pub enum LanguageIndexError {
    /// Source did not parse. `message` is the parser's diagnostic
    /// (formatted; specific format varies by parser).
    Parse { message: String },
    /// A schema node construction failed (typically because a
    /// required field was empty after extraction).
    NodeConstruction { message: String },
}

impl std::fmt::Display for LanguageIndexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Parse { message } => write!(f, "language parse: {message}"),
            Self::NodeConstruction { message } => {
                write!(f, "language node construction: {message}")
            }
        }
    }
}

impl std::error::Error for LanguageIndexError {}

/// Helper for converting byte offsets to 1-based line numbers.
///
/// Built once per source file (O(n) over content size). Query is
/// O(log n) via binary search. Schema's SourceRange expects 1-based
/// inclusive lines.
pub struct LineIndex {
    newline_offsets: Vec<usize>,
    content_len: usize,
}
