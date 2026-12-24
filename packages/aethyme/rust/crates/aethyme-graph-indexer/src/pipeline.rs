//! Glue between the filesystem walker and the storage crate.
//!
//! Phase 3.2 layer: turns `IndexedFile` records (from the
//! filesystem walker, commit 3.1) into committed-ready `Fragment`s
//! and writes them through the storage layer. Also builds the
//! per-module index shards that mirror the source structure.
//!
//! At this layer there's still no AST parsing — every fragment
//! contains just the top-level File / NonCodeFile node. Language
//! indexers (commit 3.3+) will hook in here by enriching the
//! IndexedFile records before they reach `build_fragment`.

use crate::context::IndexerContext;
use crate::coverage::{FileCoverageObservation, IndexCoverage, assemble, observe_file};
use crate::declared_apply;
use crate::declared_decisions;
use crate::filesystem::{FilesystemIndexerError, IndexedFile, WalkOptions, walk_source_tree};
use crate::language::{LanguageIndexError, LanguageIndexResult, LanguageRegistry};
use crate::php::PhpIndexer;
use crate::python::PythonIndexer;
use crate::relationships;
use crate::rust_lang::RustIndexer;
use crate::surface_flow;
use crate::typescript::TypeScriptIndexer;
use aethyme_graph_schema::NodeKind;
use aethyme_graph_storage::{
    CoverageArtifactError, CoverageFileStatus, ExclusionReason, Fragment, FragmentBuildError,
    FragmentWriteError, IndexShardWriteError, SymbolRecord, write_coverage_artifacts,
    write_fragment, write_index_shard,
};
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

mod build;
mod prune;
mod write;

use build::PerFile;
pub use build::build_fragment;
pub use build::build_index_records;
pub use build::default_registry;
use build::synthesize_module_name;
use prune::previously_indexed_paths;
use prune::prune_stale_artifacts;
pub use write::index_repo_to_disk;
pub use write::index_repo_to_disk_with;

/// One indexed file's full storage footprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltFragment {
    pub source_path: Box<str>,
    pub fragment: Fragment,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexRepoObservability {
    pub source_discovery_elapsed_us: u128,
    pub source_indexing_elapsed_us: u128,
    pub fragment_serialization_elapsed_us: u128,
    pub source_bytes_read: u64,
    pub fragment_bytes_written: u64,
    /// `Decides` edges emitted from declared front matter.
    pub decision_edges: usize,
    /// `Deprecates` edges emitted from declared front matter.
    pub deprecation_edges: usize,
    /// Declared targets that named no unique file or symbol; no edge emitted.
    pub unresolved_decision_targets: usize,
    /// One line per ignored declaration or unresolved target.
    pub declaration_diagnostics: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexRepoSummary {
    pub total_files: usize,
    pub total_skipped: usize,
    pub fragments_written: Vec<PathBuf>,
    pub shards_written: Vec<PathBuf>,
    /// Fragment and shard files removed because their source file no
    /// longer exists. Non-zero after a source file is deleted or renamed.
    pub stale_artifacts_removed: usize,
    pub counts_by_kind: BTreeMap<NodeKind, usize>,
    pub total_nodes: usize,
    pub total_edges: usize,
    pub coverage: IndexCoverage,
    pub observability: IndexRepoObservability,
}

#[derive(Debug)]
pub enum BuildFragmentError {
    Fragment(FragmentBuildError),
}

impl std::fmt::Display for BuildFragmentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Fragment(e) => write!(f, "build_fragment: {e}"),
        }
    }
}

impl std::error::Error for BuildFragmentError {}

#[derive(Debug)]
pub enum IndexRepoError {
    WriteGuard(std::io::Error),
    Walk(FilesystemIndexerError),
    Build(BuildFragmentError),
    FragmentWrite(FragmentWriteError),
    IndexShardWrite(IndexShardWriteError),
    CoverageWrite(CoverageArtifactError),
    /// Reading a source file off disk failed (e.g., file disappeared
    /// between the filesystem walk and the language-indexer read).
    ReadSource {
        source_path: Box<str>,
        message: String,
    },
    /// A language indexer rejected its input. Wraps the underlying
    /// LanguageIndexError so callers can distinguish parse failures
    /// from other failure modes.
    Language(LanguageIndexError),
}

impl std::fmt::Display for IndexRepoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WriteGuard(e) => write!(f, "index_repo: {e}"),
            Self::Walk(e) => write!(f, "index_repo: {e}"),
            Self::Build(e) => write!(f, "index_repo: {e}"),
            Self::FragmentWrite(e) => write!(f, "index_repo: {e}"),
            Self::IndexShardWrite(e) => write!(f, "index_repo: {e}"),
            Self::CoverageWrite(e) => write!(f, "index_repo: {e}"),
            Self::ReadSource {
                source_path,
                message,
            } => write!(f, "index_repo: read {source_path:?}: {message}"),
            Self::Language(e) => write!(f, "index_repo: {e}"),
        }
    }
}

impl std::error::Error for IndexRepoError {}

fn language_error_reason(error: &LanguageIndexError) -> ExclusionReason {
    match error {
        LanguageIndexError::Parse { .. } => ExclusionReason::ParseError,
        LanguageIndexError::NodeConstruction { .. } => ExclusionReason::NodeConstructionError,
    }
}

#[cfg(test)]
mod write_guard_tests {
    #[test]
    fn a_prune_only_run_cannot_mutate_a_managed_repository() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::create_dir(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join(".aethyme/graph")).unwrap();
        let stale = root.join(".aethyme/graph/gone.rs.bin");
        std::fs::write(&stale, b"preserved").unwrap();
        aethyme_graph_storage::mark_broker_managed_graph(&root.join(".git")).unwrap();
        let previous = std::collections::HashSet::from(["gone.rs".to_string()]);
        assert!(super::prune_stale_artifacts(&root, &previous, &Default::default()).is_err());
        assert_eq!(std::fs::read(stale).unwrap(), b"preserved");
    }
}
