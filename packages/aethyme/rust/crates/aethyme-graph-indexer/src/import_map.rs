//! Import/test/doc map extraction and resolution.
//!
//! This is the file-level companion to the symbol indexer: for every tracked
//! file of one commit it records which other files it imports, re-exports,
//! mocks or links to. It deliberately builds no symbols, fragments or
//! per-file artifacts, so a full build is dominated by reading blobs and
//! parsing import statements.
//!
//! The caller supplies the commit's tree ([`TreeEntry`]) and a
//! [`BlobReader`]; nothing here touches a working tree. A previous
//! [`ImportMap`] makes the build incremental: only blobs whose object id
//! changed are read and parsed, and every reference is then re-resolved from
//! the stored specifiers, so an added or deleted target is picked up without
//! re-reading its importers.
//!
//! Languages: TypeScript, TSX, JavaScript (ESM, CommonJS `require`, dynamic
//! `import()`, `vi.mock`/`jest.mock` and friends, `export ... from`,
//! re-exported bindings), Python (absolute, relative, function-local
//! imports) and Markdown (links and backticked repository paths). Code that
//! names a data file (a JSON import, or a string literal such as
//! `readFileSync('config/x.json')` or `Path(__file__).parent / 'x.json'`)
//! gets a [`EdgeKind::DataRef`] edge, but only when the literal resolves to a
//! tracked file. A literal that resolves to nothing is an edge to nothing: it
//! is kept as a specifier with no targets so that an overlay can resolve it
//! when the file appears, but it is never counted as an edge, as an unresolved
//! local reference or as an import. Resolution
//! follows `tsconfig*.json` `baseUrl`/`paths` (nearest wins, `extends`
//! followed), workspace packages from `package.json`, extension and `index`
//! probing, and Python source roots.
//!
//! Rust (`mod x;` with `#[path]`, `use` through `crate`, `self`, `super`,
//! sibling modules and workspace crates read from `Cargo.toml`) and PHP
//! (`use` through `composer.json` PSR-4 maps, constant `require`/`include`
//! paths) are read too. An external crate or class resolves to nothing.

use aethyme_graph_storage::main_graph::{
    EdgeKind, FileClass, ImportMap, Lang, LanguageCoverage, MAIN_GRAPH_SCHEMA_VERSION, MapFile,
    RawRef,
};
use lang_clock::LangClock;
pub use manifest_signature::{is_signed_manifest, manifest_signature};
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, CallExpression, Expression, ImportDeclarationSpecifier, ImportExpression,
    ModuleExportName, Statement, StringLiteral, TemplateLiteral,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::SourceType as OxcSourceType;
use php_model::PhpModel;
use rayon::prelude::*;
use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_python_ast::visitor::{Visitor as ExprVisitor, walk_expr};
use ruff_python_ast::{Expr, Stmt, StmtImport, StmtImportFrom};
use ruff_python_parser::parse_module;
use rust_model::RustModel;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

mod build;
mod config_files;
mod data_refs;
mod extract;
mod jsonc;
mod kind;
mod lang_clock;
mod manifest_signature;
mod nesting;
mod overlay;
mod packages;
mod paths;
mod php_dynamic;
mod php_extract;
mod php_include;
mod php_model;
mod php_names;
mod resolver;
mod rust_cargo;
mod rust_dirs;
mod rust_extract;
mod rust_items;
mod rust_model;
mod rust_nodes;
mod rust_paths;
mod rust_use;
mod rust_walk;
mod tsconfig;
mod unresolved;

pub use build::build_import_map;
pub use config_files::affects_resolution;
use config_files::is_config_path;
use config_files::is_python_root_marker;
pub use config_files::is_resolution_config;
use data_refs::drop_duplicate_data_refs;
use data_refs::mentions_data_extension;
use data_refs::push_data_literal;
use extract::JsCollector;
use extract::PyCollector;
use extract::PyStrings;
use extract::extract_js;
use extract::extract_markdown;
use extract::extract_python;
pub use extract::extract_refs;
pub use extract::extract_refs_checked;
use extract::first_string_argument;
use extract::string_of;
use jsonc::collect_strings;
use jsonc::json_of;
pub use kind::classify;
use kind::extension;
pub use kind::lang_of;
use nesting::EXTRACT_STACK_BYTES;
use nesting::is_nesting_checked;
use nesting::nesting_within_limit;
pub use overlay::overlay_import_map;
use packages::config_fingerprint;
use packages::parse_package;
use paths::dirname;
use paths::file_name;
use paths::join;
use paths::normalize;
#[cfg(test)]
use tsconfig::MAX_EXTENDS_PER_FILE;
use tsconfig::TsConfigLoader;
use unresolved::MAX_SPEC_BYTES;
pub use unresolved::UNRESOLVED_LOCAL;
pub(super) use unresolved::note_incomplete;
use unresolved::push_ref;
use unresolved::set_unresolved_local;

/// A blob larger than this is listed in the map but not parsed (bundles,
/// generated code, lockfiles).
pub const MAX_PARSE_BYTES: u64 = 1 << 20;

/// Cumulative blob bytes held in memory while a chunk is extracted.
const CHUNK_BYTES: u64 = 32 << 20;

const CHUNK_FILES: usize = 4096;

const MAX_CONFIG_BYTES: u64 = 512 << 10;

const MAX_CONFIG_FILES: usize = 2000;

/// An overlay of at most this many parsed files is extracted on one thread.
const INLINE_EXTRACT_FILES: usize = 24;

/// One blob of the commit's tree.
#[derive(Debug, Clone)]
pub struct TreeEntry {
    pub path: String,
    pub oid: [u8; 20],
    pub size: u64,
}

/// Reads blob contents by object id, in order. Implemented over a long-lived
/// `git cat-file --batch`; a test double serves fixtures.
pub trait BlobReader {
    fn read_blobs(&mut self, oids: &[[u8; 20]]) -> Result<Vec<Vec<u8>>, String>;
}

#[derive(Debug, Clone)]
pub struct BuildOptions {
    /// Extra Python source roots (repository-relative directories), tried
    /// after the derived ones.
    pub python_roots: Vec<String>,
    /// Extraction threads. The default is 2: the builder runs in the
    /// background.
    pub threads: usize,
    /// Ignore the previous map even when it is usable.
    pub force_full: bool,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self {
            python_roots: Vec::new(),
            threads: 2,
            force_full: false,
        }
    }
}

/// What a build did and how long each part took.
#[derive(Debug, Clone, Default)]
pub struct BuildStats {
    pub files: usize,
    pub parsed_files: usize,
    pub files_reparsed: usize,
    pub files_reused: usize,
    pub edges: usize,
    pub unresolved_local: usize,
    /// Edges that point at a data file because code names its path.
    pub data_edges: usize,
    pub incremental: bool,
    /// Why a previous map was not reused, when one was offered.
    pub full_reason: Option<&'static str>,
    pub read: Duration,
    pub extract: Duration,
    pub resolve: Duration,
    /// Time on the Rust and PHP passes (extraction, module tree, resolution),
    /// summed over threads.
    pub rust: Duration,
    pub php: Duration,
    pub coverage: BTreeMap<String, LanguageCoverage>,
}

thread_local! {
    /// Whether the extraction running on this thread dropped a specifier for
    /// its length. Read through [`extract_refs_checked`].
    static DROPPED_LONG_SPEC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// --- resolution -----------------------------------------------------------

const TS_EXTENSIONS: [&str; 10] = [
    ".ts", ".tsx", ".mts", ".cts", ".d.ts", ".js", ".jsx", ".mjs", ".cjs", ".json",
];

#[derive(Debug, Default, Clone)]
struct TsConfig {
    dir: String,
    /// `baseUrl`, resolved against the repository, when set.
    base_url: Option<String>,
    /// Directory `paths` targets are relative to.
    paths_base: String,
    paths: Vec<(String, Vec<String>)>,
}

#[derive(Debug, Default, Clone)]
struct Package {
    dir: String,
    root_entries: Vec<String>,
    exports: Vec<(String, Vec<String>)>,
}

struct Resolver<'a> {
    /// Owned when the map is being built (its files are then rewritten),
    /// borrowed for an overlay, which must not copy 15,000 paths to resolve a
    /// handful of references.
    index: HashMap<Cow<'a, str>, u32>,
    ts_chain: HashMap<String, Vec<usize>>,
    ts_configs: Vec<TsConfig>,
    packages: HashMap<String, Package>,
    python_global_roots: Vec<String>,
    python_conftest_roots: Vec<String>,
    rust: RustModel,
    php: PhpModel,
    clock: &'a LangClock,
}

/// A change between the tree a map describes and a later tree.
#[derive(Debug, Clone)]
pub enum TreeChange {
    /// Added or modified, with the blob at the later tree.
    Upsert {
        path: String,
        oid: [u8; 20],
        /// Blob size; a blob over [`MAX_PARSE_BYTES`] is listed, not read.
        size: u64,
    },
    Delete {
        path: String,
    },
}

/// What [`overlay_import_map`] did.
#[derive(Debug, Clone, Default)]
pub struct OverlayStats {
    pub files_reparsed: usize,
    pub added: usize,
    pub deleted: usize,
    pub refs_resolved: usize,
    pub read: Duration,
    pub extract: Duration,
    pub resolve: Duration,
    /// Time on the Rust and PHP passes, summed over threads.
    pub rust: Duration,
    pub php: Duration,
}

#[cfg(test)]
mod tests;
