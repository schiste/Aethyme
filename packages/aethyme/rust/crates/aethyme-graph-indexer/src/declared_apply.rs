//! Resolve declared decision targets and emit `Decides` / `Deprecates` edges.
//!
//! A target resolves only to an indexed file or to exactly one code symbol of
//! that name inside the named file. Anything else emits no edge and a
//! diagnostic: a declaration is never guessed at.

use std::collections::{BTreeSet, HashMap};

use aethyme_graph_schema::{Confidence, Edge, EdgeKind, Node, NodeId, Source};
use aethyme_graph_storage::{Fragment, FragmentBuildError};

use crate::declared_decisions::DeclaredDecisions;
use crate::pipeline::BuiltFragment;
use crate::relationships::is_code_symbol;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DeclaredDecisionStats {
    pub decision_edges: usize,
    pub deprecation_edges: usize,
    pub unresolved_decision_targets: usize,
    /// One line per ignored declaration or unresolved target.
    pub diagnostics: Vec<String>,
}

pub(crate) fn apply(
    fragments: &mut [BuiltFragment],
    declared: Vec<DeclaredDecisions>,
) -> Result<DeclaredDecisionStats, FragmentBuildError> {
    let mut stats = DeclaredDecisionStats::default();
    let mut new_edges: HashMap<String, Vec<Edge>> = HashMap::new();
    let by_path: HashMap<&str, &BuiltFragment> = fragments
        .iter()
        .map(|built| (built.source_path.as_ref(), built))
        .collect();
    for doc in declared {
        stats.diagnostics.extend(doc.diagnostics.iter().cloned());
        let mut seen = BTreeSet::new();
        for record in &doc.records {
            for target in &record.targets {
                let Some(id) = resolve(&by_path, target) else {
                    stats.unresolved_decision_targets += 1;
                    stats
                        .diagnostics
                        .push(format!("{}: unresolved target `{target}`", doc.path));
                    continue;
                };
                if !seen.insert((record.attributes.kind(), id.clone())) {
                    continue;
                }
                match record.attributes.kind() {
                    EdgeKind::Decides => stats.decision_edges += 1,
                    _ => stats.deprecation_edges += 1,
                }
                new_edges
                    .entry(doc.path.clone())
                    .or_default()
                    .push(Edge::new(
                        doc.doc.clone(),
                        id,
                        record.attributes.clone(),
                        Source::Structure,
                        Confidence::FULL,
                    ));
            }
        }
    }
    for built in fragments {
        if let Some(edges) = new_edges.remove(built.source_path.as_ref()) {
            let mut all = built.fragment.edges().to_vec();
            all.extend(edges);
            let nodes = built.fragment.nodes().to_vec();
            built.fragment = Fragment::new(&built.source_path, nodes, all)?;
        }
    }
    Ok(stats)
}

/// `path` or `path::Symbol`, relative to the repository root.
fn resolve(by_path: &HashMap<&str, &BuiltFragment>, target: &str) -> Option<NodeId> {
    let (path, symbol) = match target.split_once("::") {
        Some((path, symbol)) => (path, Some(symbol)),
        None => (target, None),
    };
    let path = path.strip_prefix("./").unwrap_or(path);
    if path.is_empty() || path.starts_with('/') || path.split('/').any(|part| part == "..") {
        return None;
    }
    let nodes = by_path.get(path)?.fragment.nodes();
    match symbol {
        None => nodes
            .iter()
            .find(|node| matches!(node, Node::File(_) | Node::NonCodeFile(_)))
            .map(|node| node.id().clone()),
        Some(name) => unique_symbol(nodes, name),
    }
}

fn unique_symbol(nodes: &[Node], name: &str) -> Option<NodeId> {
    let mut matches = nodes
        .iter()
        .filter(|node| is_code_symbol(node.kind()) && node.name() == Some(name));
    let first = matches.next()?;
    matches.next().is_none().then(|| first.id().clone())
}
