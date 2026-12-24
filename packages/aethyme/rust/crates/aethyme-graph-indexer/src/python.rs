//! Python indexer (Phase 3.3). Uses ruff's Python parser to extract
//! Function, Method, Class, and GlobalVariable nodes plus their
//! structural edges (Contains / Defines) and intra-body call
//! placeholders.
//!
//! Scope of the v1 indexer:
//!
//! - **Extracted node kinds:** Function (top-level), Method (inside
//!   Class), Class, GlobalVariable (module-level Assign / AnnAssign),
//!   UnresolvedSymbol (import placeholders — Phase 4.4).
//! - **Extracted edges:** Contains (file → top-level symbol),
//!   Defines (class → method), Imports (file → UnresolvedSymbol
//!   per imported name), Calls (function/method → UnresolvedSymbol
//!   per called target).
//! - **NOT yet extracted:** nested-function definitions inside
//!   function bodies (we extract only the outermost function, plus
//!   methods inside classes). These land in later commits as the
//!   indexer matures.
//!
//! Cross-file resolution model (Phase 4.4): for each `import` or
//! `from … import …` statement we emit one `UnresolvedSymbol` per
//! imported name plus a corresponding `Imports` edge from the file
//! node. For calls inside indexed functions/methods, we emit one
//! `UnresolvedSymbol` per syntactic callee target plus a `Calls`
//! edge from the caller. The linker pass looks up placeholders in
//! the global symbol index and rewrites edge targets to point at
//! concrete nodes (resolved cross-file edges) — that pass needs no
//! Python-specific code, only the placeholders this indexer emits.
//!
//! The parser-error path returns `LanguageIndexError::Parse` —
//! callers should log the diagnostic and continue with the
//! filesystem-only File node for that file (better-than-nothing
//! degradation).

use crate::context::IndexerContext;
use crate::filesystem::IndexedFile;
use crate::language::{LanguageIndexError, LanguageIndexResult, LanguageIndexer, LineIndex};
use aethyme_graph_schema::{
    Callable, Class, Confidence, Edge, EdgeAttributes, EdgeSite, Function, GlobalVariable, Method,
    Node, NodeId, NodeKind, ParameterSignature, Source, SourceRange, UnresolvedSymbol, Visibility,
};
use ruff_python_ast::{
    Expr, ModModule, Stmt, StmtAnnAssign, StmtAssign, StmtClassDef, StmtFunctionDef, StmtImport,
    StmtImportFrom,
    visitor::{self, Visitor},
};
use ruff_python_parser::parse_module;
use ruff_text_size::TextRange;
use std::collections::BTreeMap;

mod calls;
mod construct;
mod definitions;
mod globals;
mod imports;
mod signatures;

use calls::CallCollector;
use calls::call_target_name;
use calls::emit_call_placeholders;
use definitions::build_class;
use definitions::build_function;
use definitions::build_method;
use globals::build_global_from_ann_assign;
use globals::build_global_from_assign;
use globals::decorator_name;
use imports::emit_import_from_placeholders;
use imports::emit_import_placeholders;
use imports::structural_edge;
use signatures::parameter_signatures;
use signatures::range_to_source_range;
use signatures::synthesize_function_signature;
use signatures::visibility_from_name;

/// Indexer for `.py` / `.pyi` files via ruff's Python parser.
pub struct PythonIndexer;

impl LanguageIndexer for PythonIndexer {
    fn language(&self) -> &'static str {
        "python"
    }

    fn parser(&self) -> &'static str {
        "ruff_python_parser"
    }

    fn index_file(
        &self,
        ctx: &IndexerContext,
        indexed_file: &IndexedFile,
        content: &str,
    ) -> Result<LanguageIndexResult, LanguageIndexError> {
        let parsed = parse_module(content).map_err(|e| LanguageIndexError::Parse {
            message: format!("{e:?}"),
        })?;
        let module: &ModModule = parsed.syntax();
        let line_index = LineIndex::new(content);

        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        let file_id = indexed_file.top_node.id().clone();
        let repo = ctx.repo_name();
        let source_path = &*indexed_file.source_path;

        for stmt in &module.body {
            match stmt {
                Stmt::FunctionDef(f) => {
                    let function = build_function(
                        repo,
                        source_path,
                        f,
                        &line_index,
                        /* is_top_level */ true,
                    )?;
                    let function_id = function.id().clone();
                    nodes.push(Node::Function(function));
                    edges.push(structural_edge(
                        EdgeAttributes::Contains,
                        file_id.clone(),
                        function_id.clone(),
                    ));
                    emit_call_placeholders(
                        repo,
                        source_path,
                        &function_id,
                        &f.body,
                        &line_index,
                        &mut nodes,
                        &mut edges,
                    )?;
                }
                Stmt::ClassDef(c) => {
                    let class = build_class(repo, source_path, c, &line_index)?;
                    let class_id = class.id().clone();
                    nodes.push(Node::Class(class));
                    edges.push(structural_edge(
                        EdgeAttributes::Contains,
                        file_id.clone(),
                        class_id.clone(),
                    ));

                    // Walk class body for methods.
                    for member in &c.body {
                        if let Stmt::FunctionDef(m) = member {
                            let method =
                                build_method(repo, source_path, m, class_id.clone(), &line_index)?;
                            let method_id = method.id().clone();
                            nodes.push(Node::Method(method));
                            edges.push(structural_edge(
                                EdgeAttributes::Defines,
                                class_id.clone(),
                                method_id.clone(),
                            ));
                            emit_call_placeholders(
                                repo,
                                source_path,
                                &method_id,
                                &m.body,
                                &line_index,
                                &mut nodes,
                                &mut edges,
                            )?;
                        }
                    }
                }
                Stmt::Assign(a) => {
                    if let Some(global) =
                        build_global_from_assign(repo, source_path, a, &line_index)?
                    {
                        let global_id = global.id().clone();
                        nodes.push(Node::GlobalVariable(global));
                        edges.push(structural_edge(
                            EdgeAttributes::Contains,
                            file_id.clone(),
                            global_id,
                        ));
                    }
                }
                Stmt::AnnAssign(a) => {
                    if let Some(global) =
                        build_global_from_ann_assign(repo, source_path, a, &line_index)?
                    {
                        let global_id = global.id().clone();
                        nodes.push(Node::GlobalVariable(global));
                        edges.push(structural_edge(
                            EdgeAttributes::Contains,
                            file_id.clone(),
                            global_id,
                        ));
                    }
                }
                Stmt::Import(imp) => {
                    emit_import_placeholders(
                        repo,
                        source_path,
                        &file_id,
                        imp,
                        &mut nodes,
                        &mut edges,
                    )?;
                }
                Stmt::ImportFrom(imp) => {
                    emit_import_from_placeholders(
                        repo,
                        source_path,
                        &file_id,
                        imp,
                        &mut nodes,
                        &mut edges,
                    )?;
                }
                _ => {} // ignore other top-level statements in v1
            }
        }

        Ok(LanguageIndexResult {
            additional_nodes: nodes,
            additional_edges: edges,
        })
    }
}
