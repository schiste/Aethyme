//! TypeScript / JavaScript indexer (Phase 3.5) via `oxc_parser`.
//!
//! Handles both `.ts`/`.tsx` and `.js`/`.jsx`/`.cjs`/`.mjs` files.
//! Picked oxc over SWC and tree-sitter-typescript per the perf
//! discussion: ~2-3× faster than SWC, ~6-10× faster than
//! tree-sitter; pure-Rust; production-quality (used by oxlint).
//!
//! Extracted node kinds:
//! - Function (top-level FunctionDeclaration)
//! - Class (top-level ClassDeclaration) + Method (each
//!   ClassElement::MethodDefinition inside it)
//! - Interface (TSInterfaceDeclaration)
//! - TypeAlias (TSTypeAliasDeclaration)
//! - Enum (TSEnumDeclaration)
//! - GlobalVariable (for each VariableDeclarator with a simple
//!   identifier binding pattern at module scope)
//!
//! Each kind is extracted identically whether bare or wrapped in
//! `export` / `export default` (same node, name and line span).
//! Anonymous default exports have no name and are skipped.
//! Specifier-only exports and re-exports define nothing.
//!
//! Extracted edges:
//! - Contains (file → top-level symbol)
//! - Defines (class → method)
//! - Imports (file → UnresolvedSymbol placeholder per imported
//!   binding name; Phase 4.6 stage 1 — the linker resolves these
//!   to concrete nodes when both ends of the import live in repo)
//!
//! Deferred for later commits: arrow-function expressions assigned to
//! variables and nested function declarations. Calls in indexed functions
//! and methods use syntax-only names; the linker leaves ambiguous targets
//! unresolved.

use crate::context::IndexerContext;
use crate::filesystem::IndexedFile;
use crate::language::{LanguageIndexError, LanguageIndexResult, LanguageIndexer, LineIndex};
use crate::typescript_calls::{collect_calls, emit_call_placeholders};
use aethyme_graph_schema::{
    Callable, Class as SchemaClass, Confidence, Edge, EdgeAttributes, Enum as SchemaEnum,
    Function as SchemaFunction, GlobalVariable, Interface as SchemaInterface, Method, Node, NodeId,
    NodeKind, ParameterSignature, Source, SourceRange, TypeAlias, UnresolvedSymbol, Visibility,
};
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    BindingPattern, Class, ClassElement, Declaration, ExportDefaultDeclarationKind, Expression,
    Function as OxcFunction, ImportDeclaration, ImportDeclarationSpecifier, ModuleExportName,
    Program, PropertyKey, Statement, TSEnumDeclaration, TSInterfaceDeclaration,
    TSTypeAliasDeclaration, VariableDeclaration,
};
use oxc_parser::Parser;
use oxc_span::{SourceType as OxcSourceType, Span};

mod callables;
mod construct;
mod declarations;
mod imports;
mod signatures;
mod source;
mod statements;
mod support;
mod type_declarations;
mod types;

use callables::build_class;
use callables::build_function;
use callables::build_method;
use declarations::index_class;
use declarations::index_function;
use declarations::index_variables;
use imports::emit_ts_import_placeholders;
use signatures::parameter_signatures_for_function;
use signatures::property_key_name;
use signatures::synthesize_function_signature;
use source::format_diagnostics;
use source::source_type_for;
use source::span_to_source_range;
use statements::walk_top_level_statement;
use support::node_construction_err;
use support::structural_edge;
use type_declarations::index_enum;
use type_declarations::index_interface;
use type_declarations::index_type_alias;
use types::build_enum;
use types::build_global;
use types::build_interface;
use types::build_type_alias;

/// Indexer for `.ts`/`.tsx`/`.js`/`.jsx`/`.cjs`/`.mjs` files via oxc.
///
/// One indexer instance serves two canonical language tags: its
/// primary tag is `typescript`, and `default_registry` additionally
/// aliases it to `javascript`, which is what the filesystem walker
/// reports for `.js`/`.jsx`/`.cjs`/`.mjs` extensions (see
/// `language_map::infer_language_from_extension`). Without the alias
/// those files were classified as `javascript`, found no registered
/// indexer, and were reported as `parser_unavailable` with no
/// symbols extracted.
pub struct TypeScriptIndexer;

impl LanguageIndexer for TypeScriptIndexer {
    fn language(&self) -> &'static str {
        "typescript"
    }

    fn parser(&self) -> &'static str {
        "oxc_parser"
    }

    fn index_file(
        &self,
        ctx: &IndexerContext,
        indexed_file: &IndexedFile,
        content: &str,
    ) -> Result<LanguageIndexResult, LanguageIndexError> {
        // oxc parser uses an arena allocator. The Program references
        // memory inside the arena, so we have to do all our work
        // within the same scope where the Allocator is alive.
        let allocator = Allocator::default();
        let source_type = source_type_for(&indexed_file.source_path);
        let parser_return = Parser::new(&allocator, content, source_type).parse();

        if !parser_return.errors.is_empty() {
            // Hard parse errors. Even oxc's recoverable cases set
            // panicked=false but populate errors; we only fail loudly
            // when the parser actually panicked (couldn't recover at
            // all). Recoverable errors still produce a usable
            // program, so we proceed in those cases — capturing the
            // best partial AST is better than zero nodes for a file
            // with one syntax error.
            if parser_return.panicked {
                return Err(LanguageIndexError::Parse {
                    message: format_diagnostics(&parser_return.errors),
                });
            }
        }
        let program: &Program = &parser_return.program;
        let line_index = LineIndex::new(content);

        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        let file_id = indexed_file.top_node.id().clone();
        let repo = ctx.repo_name();
        let source_path = &*indexed_file.source_path;

        for stmt in &program.body {
            walk_top_level_statement(
                stmt,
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

/// Where a top-level walk writes its nodes and edges.
struct Sink<'s> {
    repo: &'s str,
    source_path: &'s str,
    file_id: &'s NodeId,
    line_index: &'s LineIndex,
    nodes: &'s mut Vec<Node>,
    edges: &'s mut Vec<Edge>,
}
