//! Coverage for a task class.

use super::*;

pub(in crate::store::redb::graph_store) fn subsystem_path_for_node<D: ReadableDatabase>(
    db: &D,
    node: &NodeDisplay,
) -> Result<(Option<String>, String), GraphStoreError> {
    if let Some(area_id) = &node.area_id {
        let txn = db.begin_read()?;
        if let Some(area) = read_table_node::<AreaNode>(&txn, AREAS, area_id)? {
            return Ok((Some(area.id), area.path_prefix));
        }
    }
    let path = node.path.as_deref().unwrap_or(node.display.as_str());
    let prefix = path
        .split('/')
        .take(2)
        .collect::<Vec<_>>()
        .join("/")
        .trim_matches('/')
        .to_string();
    Ok((node.area_id.clone(), prefix))
}

pub(in crate::store::redb::graph_store) fn merge_subsystem_candidate<D: ReadableDatabase>(
    db: &D,
    groups: &mut BTreeMap<String, SubsystemCandidate>,
    node: NodeDisplay,
    matched_tokens: &[String],
    rank: i32,
) -> Result<(), GraphStoreError> {
    let (id, path_prefix) = subsystem_path_for_node(db, &node)?;
    if path_prefix.is_empty() {
        return Ok(());
    }
    groups
        .entry(path_prefix.clone())
        .and_modify(|existing| {
            existing.rank += rank;
            for token in matched_tokens {
                push_unique_string(&mut existing.matched_tokens, token.clone());
            }
            if existing.nodes.len() < SUBSYSTEM_NODE_LIMIT
                && !existing
                    .nodes
                    .iter()
                    .any(|candidate| candidate.id == node.id)
            {
                existing.nodes.push(node.clone());
            }
        })
        .or_insert_with(|| SubsystemCandidate {
            id,
            path_prefix,
            matched_tokens: matched_tokens.to_vec(),
            nodes: vec![node],
            rank,
        });
    Ok(())
}

pub(in crate::store::redb::graph_store) fn subsystems_matching_from<
    D: ReadableDatabase,
    S: AsRef<str>,
>(
    db: &D,
    tokens: &[S],
) -> Result<Vec<SubsystemCandidate>, GraphStoreError> {
    let terms = bounded_query_terms(tokens);
    if terms.is_empty() {
        return Ok(Vec::new());
    }
    let mut groups = BTreeMap::new();
    for candidate in surface_flow_candidates_from(
        db,
        tokens,
        is_surface_or_file_kind,
        &surface_flow_edge_kinds(),
        generic_surface_term,
        FLOW_QUERY_LIMIT,
    )? {
        merge_subsystem_candidate(
            db,
            &mut groups,
            candidate.node,
            &candidate.matched_tokens,
            candidate.rank,
        )?;
    }
    let anchors = task_anchor_candidates_from(db, &terms, FLOW_QUERY_LIMIT)?;
    for anchor in anchors {
        merge_subsystem_candidate(
            db,
            &mut groups,
            anchor.node,
            &anchor.matched_tokens,
            anchor.signals.signal_count() as i32 * 30,
        )?;
    }
    let mut out = groups.into_values().collect::<Vec<_>>();
    out.sort_by(|left, right| {
        right
            .rank
            .cmp(&left.rank)
            .then_with(|| right.matched_tokens.len().cmp(&left.matched_tokens.len()))
            .then_with(|| left.path_prefix.cmp(&right.path_prefix))
    });
    out.truncate(FLOW_QUERY_LIMIT);
    Ok(out)
}
