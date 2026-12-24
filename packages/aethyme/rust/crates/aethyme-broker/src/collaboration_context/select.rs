//! The selection itself.

use super::*;

pub(super) fn parent(path: &[u8]) -> &[u8] {
    match path.iter().rposition(|b| *b == b'/') {
        Some(index) => &path[..index],
        None => b"",
    }
}

/// `reference` names `path` itself or a directory containing it.
fn covers(reference: &[u8], path: &[u8]) -> bool {
    path == reference
        || (path.len() > reference.len()
            && path.starts_with(reference)
            && path[reference.len()] == b'/')
}

/// Rank, budget and explain. Pure: the vectors in
/// `aethyme-broker/tests/fixtures/context_selection.json` pin it.
pub fn select(query: &SelectionQuery, candidates: &[Candidate]) -> Selection {
    let scope: BTreeSet<&[u8]> = query.scope.iter().map(Vec::as_slice).collect();
    let directories: BTreeSet<&[u8]> = scope
        .iter()
        .map(|path| parent(path))
        .filter(|dir| !dir.is_empty())
        .collect();
    let related: BTreeSet<(&[u8], &str)> = query
        .analysis
        .iter()
        .flat_map(|summary| summary.related.iter())
        .map(|(path, edge)| (path.as_slice(), edge.as_str()))
        .collect();

    let mut matched = Vec::new();
    for (index, candidate) in candidates.iter().enumerate() {
        if !candidate.visible {
            continue;
        }
        let changed: BTreeSet<&[u8]> = candidate.changed.iter().map(Vec::as_slice).collect();
        // (kind, values, total)
        let mut sets: Vec<(ReasonKind, Vec<ReasonValue>, usize)> = Vec::new();
        let overlap: Vec<ReasonValue> = changed
            .iter()
            .filter(|path| scope.contains(*path))
            .map(|path| ReasonValue::Path(path.to_vec()))
            .collect();
        let total = overlap.len();
        sets.push((ReasonKind::PathOverlap, overlap, total));
        let refs: BTreeSet<&str> = candidate
            .brief
            .iter()
            .flat_map(|brief| brief.scope_refs.iter())
            .filter(|reference| scope.iter().any(|path| covers(reference.as_bytes(), path)))
            .map(String::as_str)
            .collect();
        let refs: Vec<ReasonValue> = refs
            .into_iter()
            .map(|reference| ReasonValue::ScopeRef(reference.to_string()))
            .collect();
        let total = refs.len();
        sets.push((ReasonKind::BriefScopeRef, refs, total));
        let edges: Vec<ReasonValue> = related
            .iter()
            .filter(|(path, _)| changed.contains(path))
            .map(|(path, edge)| ReasonValue::Edge(path.to_vec(), edge.to_string()))
            .collect();
        let total = related
            .iter()
            .filter(|(path, _)| changed.contains(path))
            .map(|(path, _)| *path)
            .collect::<BTreeSet<_>>()
            .len();
        sets.push((ReasonKind::ImpactEdge, edges, total));
        let same: Vec<ReasonValue> = changed
            .iter()
            .filter(|path| !scope.contains(*path) && directories.contains(parent(path)))
            .map(|path| ReasonValue::Path(path.to_vec()))
            .collect();
        let total = same.len();
        sets.push((ReasonKind::SameDirectory, same, total));
        sets.retain(|(_, values, _)| !values.is_empty());
        let Some((strongest, _, primary)) = sets.first() else {
            continue;
        };
        let key = (
            *strongest,
            std::cmp::Reverse(*primary),
            std::cmp::Reverse(candidate.seq),
            candidate.id.clone(),
        );
        matched.push((key, index, sets));
    }
    matched.sort_by(|a, b| a.0.cmp(&b.0));

    let budget = query.budget;
    let mut items = Vec::new();
    let mut brief_tokens = 0;
    let mut truncated_by = BTreeSet::new();
    for (_, index, sets) in &matched {
        if items.len() == budget.max_items {
            truncated_by.insert("max_items");
            break;
        }
        let reasons = sets
            .iter()
            .map(|(kind, values, total)| {
                if values.len() > budget.max_matched_paths {
                    truncated_by.insert("matched_paths");
                }
                Reason {
                    kind: *kind,
                    values: values
                        .iter()
                        .take(budget.max_matched_paths)
                        .cloned()
                        .collect(),
                    total: *total,
                }
            })
            .collect();
        let brief_included = candidates[*index].brief.as_ref().map(|brief| {
            if brief_tokens + brief.tokens <= budget.max_brief_tokens {
                brief_tokens += brief.tokens;
                true
            } else {
                truncated_by.insert("brief_tokens");
                false
            }
        });
        items.push(Selected {
            candidate: *index,
            rank: items.len() + 1,
            reasons,
            brief_included,
        });
    }

    let mut gaps = BTreeSet::new();
    let mut stale = false;
    if !query.has_source {
        gaps.insert("no_reader_source".to_string());
    }
    if query.analysis.is_empty() {
        gaps.insert("no_dependency_analysis".to_string());
    }
    for summary in &query.analysis {
        if summary.status != Status::Complete {
            gaps.insert(format!("analysis_{}", summary.status.as_str()));
        }
        if summary.status == Status::Stale {
            stale = true;
        }
        if !summary.scoped {
            gaps.insert("analysis_not_scoped".into());
        }
        match summary.binding {
            Binding::Bound => {}
            Binding::OtherSource => {
                gaps.insert("analysis_other_source".into());
                stale = true;
            }
            Binding::Unbound => {
                gaps.insert("analysis_subject_unbound".into());
            }
        }
    }
    if query.related_truncated {
        gaps.insert("analysis_related_truncated".into());
        truncated_by.insert("related_paths");
    }
    if query.candidates_truncated {
        gaps.insert("candidates_truncated".into());
        truncated_by.insert("candidates");
    }
    for id in &query.unreadable {
        gaps.insert(format!("contribution_unreadable:{id}"));
    }
    let freshness = if stale {
        ContextFreshness::Stale
    } else if query.has_source {
        ContextFreshness::Exact
    } else {
        ContextFreshness::Unknown
    };
    Selection {
        items,
        matched: matched.len(),
        brief_tokens,
        truncated_by,
        gaps,
        freshness,
    }
}
