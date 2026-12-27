//! Area and configuration anchors for explaining a repository.

use super::*;

pub(super) fn code_file_anchors(map: &RepositoryMap, query: &str, limit: usize) -> Vec<Anchor> {
    let lowered_query = query.to_ascii_lowercase();
    let mut anchors = map
        .files
        .iter()
        .filter(|file| matches!(file.role, FileRole::Source | FileRole::Test))
        .filter_map(|file| {
            let lowered_path = file.path.to_ascii_lowercase();
            let basename = lowered_path
                .rsplit('/')
                .next()
                .unwrap_or(lowered_path.as_str());
            let score = if basename == format!("{lowered_query}.py")
                || basename == format!("{lowered_query}.rs")
                || basename == format!("{lowered_query}.ts")
                || basename == format!("{lowered_query}.js")
                || basename == format!("{lowered_query}.gd")
            {
                220
            } else if basename.starts_with(&lowered_query) {
                170
            } else if basename.contains(&lowered_query) {
                140
            } else if lowered_path.contains(&lowered_query) {
                100
            } else {
                return None;
            };
            Some((
                score,
                Anchor::new(
                    AnchorKind::File,
                    &file.path,
                    Some(&file.path),
                    format!("code file path match ({query})"),
                ),
            ))
        })
        .collect::<Vec<_>>();

    anchors.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| left.1.id.cmp(&right.1.id))
    });
    anchors.truncate(limit);
    anchors.into_iter().map(|(_, anchor)| anchor).collect()
}

pub(super) fn code_file_anchors_redb(
    overview: &OverviewV2,
    query: &str,
    limit: usize,
) -> Vec<Anchor> {
    let lowered_query = query.to_ascii_lowercase();
    let mut anchors = overview
        .files
        .iter()
        .filter(|file| matches!(file.role, FileRole::Source | FileRole::Test))
        .filter_map(|file| {
            let lowered_path = file.path.to_ascii_lowercase();
            let basename = lowered_path
                .rsplit('/')
                .next()
                .unwrap_or(lowered_path.as_str());
            let score = if basename == format!("{lowered_query}.py")
                || basename == format!("{lowered_query}.rs")
                || basename == format!("{lowered_query}.ts")
                || basename == format!("{lowered_query}.js")
                || basename == format!("{lowered_query}.gd")
            {
                220
            } else if basename.starts_with(&lowered_query) {
                170
            } else if basename.contains(&lowered_query) {
                140
            } else if lowered_path.contains(&lowered_query) {
                100
            } else {
                return None;
            };
            Some((
                score,
                Anchor::new(
                    AnchorKind::File,
                    &file.path,
                    Some(&file.path),
                    format!("code file path match ({query})"),
                ),
            ))
        })
        .collect::<Vec<_>>();

    anchors.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| left.1.id.cmp(&right.1.id))
    });
    anchors.truncate(limit);
    anchors.into_iter().map(|(_, anchor)| anchor).collect()
}

pub(super) fn symbol_anchors_redb(
    store: &ReadOnlyGraphStore,
    queries: &[String],
    limit: usize,
    reason_prefix: Option<&str>,
) -> Result<Vec<Anchor>, GraphStoreError> {
    if queries.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }

    let lowered_tokens = queries
        .iter()
        .filter(|token| !token.is_empty())
        .map(|token| token.to_ascii_lowercase())
        .collect::<Vec<_>>();
    if lowered_tokens.is_empty() {
        return Ok(Vec::new());
    }

    let query = queries.join(" ");
    let mut candidates = store.symbols_matching_with(
        &query,
        SymbolMatchOptions {
            limit: limit.saturating_mul(8).max(50),
            ..SymbolMatchOptions::default()
        },
    )?;
    // Change anchors are code symbols (functions/classes), mirroring
    // symbol_anchors on the RepositoryMap side. Surface/Flow annotation
    // nodes also satisfy the store's symbol lookup but have no call
    // adjacency, so anchoring on them starves task-next of neighbors.
    candidates.retain(|candidate| {
        matches!(
            candidate.symbol.kind,
            StoredNodeKind::Function | StoredNodeKind::Class
        )
    });
    let mut anchors = Vec::new();
    for candidate in candidates {
        let area_name = match candidate.symbol.area_id.as_deref() {
            Some(area_id) => store
                .node_display(area_id)?
                .map(|area| area.name.to_ascii_lowercase()),
            None => None,
        };
        let Some((score, matched)) = score_symbol(
            &candidate.symbol.name,
            &candidate.symbol.path,
            area_name.as_deref(),
            &lowered_tokens,
        ) else {
            continue;
        };
        let kind = match candidate.symbol.kind {
            StoredNodeKind::Class => "class",
            _ => "function",
        };
        let anchor = Anchor::new(
            AnchorKind::Symbol,
            candidate.symbol.id,
            Some(candidate.symbol.path.clone()),
            format!(
                "{}{}-name-match via {}",
                reason_prefix.unwrap_or_default(),
                kind,
                matched.join("+")
            ),
        );
        anchors.push((
            score,
            candidate.symbol.path,
            candidate.symbol.line,
            candidate.symbol.name,
            anchor,
        ));
    }

    anchors.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| left.1.cmp(&right.1))
            .then_with(|| left.2.cmp(&right.2))
            .then_with(|| left.3.cmp(&right.3))
    });

    let mut out = Vec::new();
    for (_, _, _, _, anchor) in anchors {
        if !out.contains(&anchor) {
            out.push(anchor);
        }
        if out.len() == limit {
            break;
        }
    }
    Ok(out)
}
