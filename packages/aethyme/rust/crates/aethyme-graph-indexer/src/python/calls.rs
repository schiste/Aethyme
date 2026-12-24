//! Placeholders for calls.

use super::*;

mod collector;

pub(in crate::python) use collector::CallCollector;

// ─── Calls (V2/#28 foundation) ───────────────────────────────────────
//
// Calls mirror the import placeholder pattern: the language indexer
// records syntactic evidence local to a file, and the generic linker
// later rewrites the placeholder to a concrete node when there is
// enough unambiguous repository context.

pub(in crate::python) fn emit_call_placeholders(
    repo: &str,
    source_path: &str,
    caller_id: &NodeId,
    body: &[Stmt],
    line_index: &LineIndex,
    nodes: &mut Vec<Node>,
    edges: &mut Vec<Edge>,
) -> Result<(), LanguageIndexError> {
    let calls = collect_calls(body, line_index);
    for (target_name, sites) in calls {
        let placeholder =
            UnresolvedSymbol::new(repo, source_path, &target_name, None, caller_id.clone())
                .map_err(|e| LanguageIndexError::NodeConstruction {
                    message: e.to_string(),
                })?;
        let placeholder_id = placeholder.id().clone();
        nodes.push(Node::UnresolvedSymbol(placeholder));
        edges.push(
            Edge::new(
                caller_id.clone(),
                placeholder_id,
                EdgeAttributes::Calls,
                Source::Code,
                Confidence::from_milli(850).expect("850 is within confidence range"),
            )
            .with_sites(sites),
        );
    }
    Ok(())
}

fn collect_calls(body: &[Stmt], line_index: &LineIndex) -> BTreeMap<String, Vec<EdgeSite>> {
    let mut collector = CallCollector {
        line_index,
        calls: BTreeMap::new(),
    };
    collector.visit_body(body);
    collector.calls
}

pub(in crate::python) fn call_target_name(expr: &Expr) -> Option<String> {
    let name = dotted_expr_name(expr)?;
    let root = name.split('.').next().unwrap_or(&name);
    if matches!(root, "self" | "cls" | "super") {
        return None;
    }
    Some(name)
}

fn dotted_expr_name(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Name(n) => Some(n.id.as_str().to_string()),
        Expr::Attribute(a) => {
            let prefix = dotted_expr_name(&a.value)?;
            Some(format!("{prefix}.{}", a.attr.as_str()))
        }
        _ => None,
    }
}
