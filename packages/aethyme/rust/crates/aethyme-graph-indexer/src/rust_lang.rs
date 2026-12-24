//! Rust indexer (Phase 3.6) via rust-analyzer's `ra_ap_syntax` crate.
//!
//! ra_ap_syntax is the same parser that powers rust-analyzer's
//! IDE features. Pure Rust, MIT/Apache-2.0, optimized for both
//! cold and incremental parses. Picked over `syn` because syn is
//! proc-macro-oriented (small token streams, narrow API surface);
//! ra_ap_syntax is designed for full source files at IDE
//! responsiveness.
//!
//! Extracted node kinds:
//! - Function (top-level `fn`)
//! - Method (each `fn` inside a `trait` block — its receiver_type
//!   is the trait's NodeId)
//! - Struct, Enum, Trait, TypeAlias
//! - GlobalVariable (top-level `const` / `static`)
//!
//! Extracted edges:
//! - Contains (file → top-level symbol)
//! - Defines (trait → trait method)
//! - Imports (file → UnresolvedSymbol placeholder per imported
//!   binding name from each `use` statement; Phase 4.6 stage 1 —
//!   the linker resolves these to concrete nodes when both ends
//!   of the import live in repo)
//! - Calls (callable → UnresolvedSymbol placeholder per syntactic
//!   callee). See `rust_calls` for the extraction rules, the
//!   `::`-to-dotted normalization, and the deliberate omissions
//!   (method calls, macro invocations, prelude constructors).
//!
//! Deferred for later commits:
//! - `impl` block methods. v1 emits these as Functions because
//!   the impl block's target type sits in a different syntactic
//!   block, and resolving "impl Foo {}" → "struct Foo {}" needs
//!   cross-block resolution that doesn't exist yet. Methods
//!   defined inside `trait` blocks DO emit as Methods because the
//!   trait NodeId is in scope.
//! - `union` is mapped to Struct (no Union kind in the schema).
//! - Nested module items (`mod inner { fn ... }`). v1 walks only
//!   the file's top-level items.

use crate::context::IndexerContext;
use crate::filesystem::IndexedFile;
use crate::language::{LanguageIndexError, LanguageIndexResult, LanguageIndexer, LineIndex};
use crate::rust_calls;
use aethyme_graph_schema::{
    Callable, Confidence, Edge, EdgeAttributes, Enum as SchemaEnum, Function as SchemaFunction,
    GlobalVariable, Method, Node, NodeId, NodeKind, ParameterSignature, Source, SourceRange,
    Struct as SchemaStruct, Trait as SchemaTrait, TypeAlias, UnresolvedSymbol, Visibility,
};
use ra_ap_syntax::ast::{HasModuleItem, HasName, HasVisibility};
use ra_ap_syntax::{AstNode, Edition, SourceFile, SyntaxNode, ast};

mod callables;
mod calls_refresh;
mod construct;
mod references;
mod support;
mod syntax;
mod types;
mod walk;

use callables::build_function;
use callables::build_method_for_trait;
pub use calls_refresh::replace_rust_calls;
use references::emit_calls_for_fn;
use references::flatten_use_tree;
use support::node_construction_err;
use support::structural_edge;
use syntax::node_range;
use syntax::synthesize_function_signature;
use syntax::visibility_from_rust;
use types::build_enum;
use types::build_struct;
use types::build_trait;
use types::build_type_alias;
use walk::walk_top_level_item;

/// Indexer for `.rs` files via ra_ap_syntax.
pub struct RustIndexer;

impl LanguageIndexer for RustIndexer {
    fn language(&self) -> &'static str {
        "rust"
    }

    fn parser(&self) -> &'static str {
        "ra_ap_syntax"
    }

    fn index_file(
        &self,
        ctx: &IndexerContext,
        indexed_file: &IndexedFile,
        content: &str,
    ) -> Result<LanguageIndexResult, LanguageIndexError> {
        // ra_ap_syntax produces a syntax tree even on parse errors;
        // we proceed with the partial tree and capture errors only
        // when we want to surface them. v1 ignores them (the
        // produced nodes are still useful).
        let parse = SourceFile::parse(content, Edition::CURRENT);
        let file = parse.tree();
        let line_index = LineIndex::new(content);

        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        let file_id = indexed_file.top_node.id().clone();
        let repo = ctx.repo_name();
        let source_path = &*indexed_file.source_path;

        for item in file.items() {
            walk_top_level_item(
                &item,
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
