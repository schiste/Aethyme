//! PHP indexer (Phase 3.7) via tree-sitter-php.
//!
//! This is the ONE documented C-dependency exception in the
//! indexer crate. The pure-Rust PHP parser ecosystem
//! (`php-parser-rs`) is too thin to ship against MediaWiki-scale
//! workloads; tree-sitter-php is the production-tested choice.
//!
//! Extracted node kinds:
//! - Function (top-level `function`)
//! - Method (inside `class`/`interface`/`trait` block)
//! - Class
//! - Interface
//! - Trait
//! - GlobalVariable (top-level `const` declarations)
//!
//! Extracted edges:
//! - Contains (file → top-level symbol)
//! - Defines (class/interface/trait → method)
//! - Imports (file → UnresolvedSymbol placeholder per imported
//!   binding name from each `use` namespace statement; Phase 4.6
//!   stage 1 — the linker resolves these to concrete nodes when
//!   both ends of the import live in repo)
//!
//! Deferred for later commits:
//! - `namespace` walking: namespace_definition nodes contain
//!   nested classes/functions; v1 walks namespaced content as if
//!   it were at file scope. Namespace-as-Module nodes lands later.
//! - Property declarations as Field nodes.
//! - `require`/`require_once`/`include`/`include_once` imports —
//!   file-level rather than namespace-level; deferred.
//! - Cross-file Calls edges.

use crate::context::IndexerContext;
use crate::filesystem::IndexedFile;
use crate::language::{LanguageIndexError, LanguageIndexResult, LanguageIndexer, LineIndex};
use aethyme_graph_schema::{
    Callable, Class as SchemaClass, Confidence, Edge, EdgeAttributes, Function as SchemaFunction,
    GlobalVariable, Interface as SchemaInterface, Method, Node as SchemaNode, NodeId, NodeKind,
    ParameterSignature, Source, SourceRange, Trait as SchemaTrait, UnresolvedSymbol, Visibility,
};
use std::sync::Mutex;
use tree_sitter::{Node, Parser, Tree};

mod callables;
mod imports;
mod signatures;
mod support;
mod syntax;
mod types;
mod walk;

use callables::build_function;
use callables::build_method;
use imports::emit_php_use_placeholders;
use signatures::php_method_is_static;
use signatures::php_method_visibility;
use signatures::synthesize_function_signature;
use signatures::synthesize_method_signature;
use support::node_construction_err;
use support::node_text;
use support::structural_edge;
use syntax::field_text;
use syntax::first_named_child_named;
use syntax::first_named_child_text;
use syntax::node_range;
use types::build_class;
use types::build_interface;
use types::build_trait;
use walk::walk_top_level;

/// Indexer for `.php` files via tree-sitter-php.
///
/// Wraps the tree-sitter Parser in a Mutex so the indexer can be
/// Send + Sync (required by the LanguageIndexer trait). Each
/// `index_file` call acquires the mutex briefly to parse — the
/// rayon-parallel pipeline serializes parse calls but parallelizes
/// the surrounding I/O + node construction.
pub struct PhpIndexer {
    parser: Mutex<Parser>,
}

impl PhpIndexer {
    pub fn new() -> Result<Self, LanguageIndexError> {
        let mut parser = Parser::new();
        let language: tree_sitter::Language = tree_sitter_php::LANGUAGE_PHP.into();
        parser
            .set_language(&language)
            .map_err(|e| LanguageIndexError::Parse {
                message: format!("set tree-sitter-php language: {e}"),
            })?;
        Ok(PhpIndexer {
            parser: Mutex::new(parser),
        })
    }
}

impl LanguageIndexer for PhpIndexer {
    fn language(&self) -> &'static str {
        "php"
    }

    fn parser(&self) -> &'static str {
        "tree_sitter_php"
    }

    fn index_file(
        &self,
        ctx: &IndexerContext,
        indexed_file: &IndexedFile,
        content: &str,
    ) -> Result<LanguageIndexResult, LanguageIndexError> {
        let tree: Tree = {
            let mut parser = self.parser.lock().map_err(|_| LanguageIndexError::Parse {
                message: "PHP parser mutex poisoned".to_string(),
            })?;
            parser
                .parse(content, None)
                .ok_or_else(|| LanguageIndexError::Parse {
                    message: "tree-sitter-php returned no tree".to_string(),
                })?
        };

        let root = tree.root_node();
        let line_index = LineIndex::new(content);

        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        let file_id = indexed_file.top_node.id().clone();
        let repo = ctx.repo_name();
        let source_path = &*indexed_file.source_path;

        let mut cursor = root.walk();
        for child in root.named_children(&mut cursor) {
            walk_top_level(
                child,
                content,
                repo,
                source_path,
                &file_id,
                &line_index,
                &mut nodes,
                &mut edges,
            )?;
        }

        Ok(LanguageIndexResult {
            additional_nodes: nodes,
            additional_edges: edges,
        })
    }
}
