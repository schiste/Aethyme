//! Filesystem-only indexer: walks a repo's source tree and produces
//! one `IndexedFile` per file with just the top-level node (`File`
//! or `NonCodeFile`). Language-specific indexers (commits 3.2+)
//! consume these and append symbol-level nodes + edges.
//!
//! The walker honors a default ignore list (`.git/`, `.aethyme/`,
//! `node_modules/`, `target/`, etc.) which can be extended via
//! [`WalkOptions`].

use crate::context::IndexerContext;
use crate::language_map::{FileClassification, classify_file};
use aethyme_graph_schema::{
    File, FileConstructionError, Node, NonCodeFile, NonCodeFileConstructionError,
};
use blake3::Hasher;
use std::path::Path;
use walkdir::WalkDir;

mod metadata;
mod walk;

use metadata::non_code_format_label;
use metadata::read_metadata;
pub use walk::walk_source_tree;

/// One file's contribution to the per-file fragment: the top-level
/// File or NonCodeFile node, ready to be the seed of a Fragment.
///
/// Language indexers (commits 3.2+) extend this with symbol-level
/// nodes + edges before the Fragment is finalized.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedFile {
    /// Repo-relative path (e.g. "src/cli.py"). Same form as the
    /// `source_path` argument used by the storage crate.
    pub source_path: Box<str>,
    /// The top-level node for this file (File or NonCodeFile).
    pub top_node: Node,
    /// Detected language for code files; the format's canonical
    /// name for non-code files. Empty for ignored files (which
    /// are filtered out before reaching the result).
    pub language: Box<str>,
}

/// Options controlling the filesystem walk.
///
/// `extra_ignore_dirs` extends the default ignore list (relative
/// to the repo root, no leading slash, e.g. "build" or
/// "vendor/cache"). The defaults catch the universally-ignored
/// directories; consumers add project-specific entries as needed.
#[derive(Debug, Clone, Default)]
pub struct WalkOptions {
    pub extra_ignore_dirs: Vec<String>,
    pub max_file_size_bytes: Option<u64>,
}

/// Result of walking a source tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilesystemIndexResult {
    /// One `IndexedFile` per recognized source file.
    pub files: Vec<IndexedFile>,
    /// Files the walker encountered but skipped (size limit,
    /// extension not recognized, etc.). Caller can log these to
    /// audit coverage.
    pub skipped: Vec<SkippedFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedFile {
    pub source_path: Box<str>,
    pub reason: SkipReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    UnrecognizedExtension,
    OverSizeLimit,
    ReadError,
}

#[derive(Debug)]
pub enum FilesystemIndexerError {
    Walk { message: String },
    FileNode(FileConstructionError),
    NonCodeNode(NonCodeFileConstructionError),
}

impl std::fmt::Display for FilesystemIndexerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Walk { message } => {
                write!(f, "filesystem walk failed: {message}")
            }
            Self::FileNode(e) => write!(f, "File node construction: {e}"),
            Self::NonCodeNode(e) => {
                write!(f, "NonCodeFile node construction: {e}")
            }
        }
    }
}

impl std::error::Error for FilesystemIndexerError {}
