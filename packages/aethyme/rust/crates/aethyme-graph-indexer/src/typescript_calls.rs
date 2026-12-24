//! TypeScript and JavaScript call-site extraction.
//!
//! Calls are recorded against the nearest indexed top-level function or
//! class method. The linker resolves imported bindings and unambiguous
//! same-file names; calls through inferred receiver types are deliberately
//! left unresolved rather than guessed.

use crate::language::{LanguageIndexError, LineIndex};
use aethyme_graph_schema::{
    Confidence, Edge, EdgeAttributes, EdgeSite, Node, NodeId, Source, UnresolvedSymbol,
};
use oxc_ast::ast::{
    ArrowFunctionExpression, CallExpression, Class, Expression, Function, FunctionBody,
    NewExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::scope::ScopeFlags;
use std::collections::BTreeMap;

mod collector;
mod placeholders;
mod record;

use collector::CallCollector;
use placeholders::callee_name;
pub(super) use placeholders::emit_call_placeholders;

/// Collect direct and constructor call sites in one indexed callable body.
///
/// Nested functions, arrows, and classes own their own execution context;
/// their calls must not be attributed to the enclosing callable.
pub(super) fn collect_calls(
    body: &FunctionBody,
    line_index: &LineIndex,
) -> BTreeMap<String, Vec<EdgeSite>> {
    let mut collector = CallCollector {
        line_index,
        calls: BTreeMap::new(),
    };
    for statement in &body.statements {
        collector.visit_statement(statement);
    }
    collector.calls
}
