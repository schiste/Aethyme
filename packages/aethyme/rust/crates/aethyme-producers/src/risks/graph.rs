//! Risks read off the committed fragments.

use std::collections::{HashMap, HashSet};

use aethyme_graph_schema::{EdgeKind, Node, NodeId, NodeKind};
use aethyme_graph_storage::{Fragment, FragmentStore};

use super::{RiskArea, RiskFlag, RiskLevel};
use crate::ProducerError;

const SHARED_CORE_HIGH_THRESHOLD: usize = 5;

const SHARED_CORE_LOW_THRESHOLD: usize = 3;

const DESTRUCTIVE_PATTERNS: &[&str] = &[
    "delete", "drop", "destroy", "remove", "truncate", "reset", "purge", "wipe",
];

/// Read every fragment in the store into memory so the pure risk-
/// source helpers can borrow a `&[Fragment]`. The store API surfaces
/// `StoreOpenError` / `FragmentReadError` (not `StoreLookupError`),
/// so these map to [`ProducerError::Other`] rather than the typed
/// `Storage` bucket.
pub(super) fn read_all_fragments(store: &FragmentStore) -> Result<Vec<Fragment>, ProducerError> {
    let paths = store
        .list_indexed_source_paths()
        .map_err(|e| ProducerError::Other(format!("list_indexed_source_paths failed: {e}")))?;
    let mut fragments = Vec::with_capacity(paths.len());
    for path in paths {
        let fragment = store
            .read_fragment(&path)
            .map_err(|e| ProducerError::Other(format!("read_fragment({path}) failed: {e}")))?;
        fragments.push(fragment);
    }
    Ok(fragments)
}

/// Flag files that are imported by many others ("shared core").
///
/// Port of the engine's `shared_core_risks`, translated from the
/// `RepositoryMap` edge model to the fragment edge model:
///
/// - Engine: `EdgeKind::Imports` && `edge.to.starts_with("file:")`.
/// - Producer: [`EdgeKind::Imports`] && the destination
///   [`NodeId`]'s [`kind`](NodeId::kind) is [`NodeKind::File`].
///
/// File-targeted import edges arise from *namespace* imports, which
/// the linker resolves to a `File` node (named imports resolve to
/// symbol nodes and are not counted — same as the engine's `file:`
/// prefix gate). In-degree is the count of **distinct importers**
/// (`src_id`) per imported file, mirroring the engine's
/// `HashSet<edge.from>`.
pub(super) fn shared_core_risks(fragments: &[Fragment]) -> Vec<RiskFlag> {
    // dst file NodeId -> set of distinct importer NodeIds.
    let mut importers: HashMap<&NodeId, HashSet<&NodeId>> = HashMap::new();
    // dst file NodeId -> its path, for the risk scope.
    let mut file_id_to_path: HashMap<&NodeId, &str> = HashMap::new();

    for fragment in fragments {
        for node in fragment.nodes() {
            if let Node::File(file) = node {
                file_id_to_path.insert(file.id(), file.path());
            }
        }
        for edge in fragment.edges() {
            if edge.kind() == EdgeKind::Imports && edge.dst_id().kind() == NodeKind::File {
                importers
                    .entry(edge.dst_id())
                    .or_default()
                    .insert(edge.src_id());
            }
        }
    }

    let mut risks = Vec::new();
    for (file_id, from_set) in &importers {
        let in_degree = from_set.len();
        if in_degree < SHARED_CORE_LOW_THRESHOLD {
            continue;
        }
        // Fall back to the raw id string if no File node carried the
        // path — same defensive default as the engine.
        let scope = file_id_to_path
            .get(file_id)
            .copied()
            .unwrap_or_else(|| file_id.as_str());
        if in_degree >= SHARED_CORE_HIGH_THRESHOLD {
            risks.push(RiskFlag::new(
                scope,
                RiskArea::SharedCore,
                RiskLevel::Medium,
                format!("imported by {in_degree} files (shared core)"),
            ));
        } else {
            risks.push(RiskFlag::new(
                scope,
                RiskArea::SharedCore,
                RiskLevel::Low,
                format!("imported by {in_degree} files (moderate coupling)"),
            ));
        }
    }
    risks
}

/// Flag files containing destructively-named functions.
///
/// Port of the engine's `destructive_risks`. The engine grouped
/// matches by `function.file_path`; in the fragment model every node
/// belongs to exactly one fragment whose [`file_path`](Fragment::file_path)
/// *is* that source file, so we group by fragment path for free. Name
/// order within the joined reason follows `fragment.nodes()` order,
/// which `Fragment::new` sorts — so the string is stable run-to-run.
pub(super) fn destructive_risks(fragments: &[Fragment]) -> Vec<RiskFlag> {
    let mut risks = Vec::new();
    for fragment in fragments {
        let mut names: Vec<&str> = Vec::new();
        for node in fragment.nodes() {
            if let Node::Function(_) = node
                && let Some(name) = node.name()
            {
                let lower = name.to_ascii_lowercase();
                if DESTRUCTIVE_PATTERNS
                    .iter()
                    .any(|pattern| lower.contains(pattern))
                {
                    names.push(name);
                }
            }
        }
        if !names.is_empty() {
            risks.push(RiskFlag::new(
                fragment.file_path(),
                RiskArea::Destructive,
                RiskLevel::Medium,
                format!("destructive operations: {}", names.join(", ")),
            ));
        }
    }
    risks
}
