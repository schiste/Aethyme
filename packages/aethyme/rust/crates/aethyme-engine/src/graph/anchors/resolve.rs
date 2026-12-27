//! Area and configuration anchors for explaining a repository.

use super::*;

pub fn resolve_anchors(map: &RepositoryMap, task: &TaskInput, limit: usize) -> Vec<Anchor> {
    let mut anchors = Vec::new();

    match task.kind {
        TaskKind::ExplainRepo => {
            if let Some(readme) = &map.snapshot.readme_path {
                anchors.push(Anchor::new(
                    AnchorKind::File,
                    readme,
                    Some(readme),
                    "repository readme",
                ));
            }
            anchors.extend(explain_repo_doc_anchors(map, 1));
            anchors.extend(explain_repo_area_anchors(map, 2));
            anchors.extend(explain_repo_entrypoint_anchors(map, 1));
            anchors.extend(explain_repo_config_anchors(map, 1));
        }
        TaskKind::NavigateConfigOwnership => {
            let queries = candidate_queries(task);
            anchors.extend(area_anchors(map, &queries, true, 1));
            anchors.extend(navigation_config_anchors(map, task, &queries, 1));
            if anchors.len() < limit {
                for config in
                    config_anchors(map, task, &queries, limit.saturating_sub(anchors.len()))
                {
                    if !anchors.contains(&config) {
                        anchors.push(config);
                    }
                    if anchors.len() == limit {
                        break;
                    }
                }
            }
        }
        TaskKind::ChangeSymbol | TaskKind::TraceImpact => {
            // File references from task text get highest priority
            anchors.extend(file_reference_anchors(map, task, limit));

            let mut queries = candidate_queries(task);
            if queries.is_empty() {
                queries.push(task.normalized.clone());
            }
            // Single multi-token call — same rationale as the Unknown
            // arm at 2026-05-12. Per-token loops short-circuit the
            // compound-name scoring.
            let prefix = if task.kind == TaskKind::TraceImpact {
                "impact symbol via "
            } else {
                "change symbol via "
            };
            for hit in symbol_search_multi(map, &queries, limit) {
                anchors.push(Anchor::new(
                    AnchorKind::Symbol,
                    hit.id,
                    Some(hit.file),
                    format!("{}{}", prefix, hit.reason),
                ));
            }
            if anchors.len() < limit {
                for query in &queries {
                    for anchor in code_file_anchors(map, query, limit.saturating_sub(anchors.len()))
                    {
                        if !anchors.contains(&anchor) {
                            anchors.push(anchor);
                        }
                        if anchors.len() == limit {
                            break;
                        }
                    }
                    if anchors.len() == limit {
                        break;
                    }
                }
            }
            if anchors.len() < limit && wants_area_anchor(task) {
                anchors.extend(area_anchors(
                    map,
                    &queries,
                    true,
                    limit.saturating_sub(anchors.len()),
                ));
            }
        }
        _ => {
            // Unknown (residual) tasks: mirror the ChangeSymbol arm's
            // priority order — specific signals (file refs, symbols,
            // code-file matches, configs) first; broad area anchors as
            // a filler.
            //
            // Pre-2026-05-10, this arm ran `area_anchors` BEFORE
            // `symbol_search`. On narrative queries with many candidate
            // tokens (e.g., a bug description like "Viewing a diff/
            // revision on a watchlisted page marks all revisions as
            // 'seen'..."), the 5 area-name matches saturated `limit`
            // before symbol hits got a chance — even when matching
            // symbols clearly existed (`showDiffPage`, `doViewUpdates`,
            // `mapDiffPrevNext`, etc.). The MediaWiki bug-fix-1
            // recall gap traced directly to this ordering.
            //
            // Areas still appear when no specific anchor fills the
            // slot, preserving the "broad orientation" value of the
            // Unknown arm for genuinely-exploratory queries (e.g.
            // "what's in includes/?" — area-heavy is the right answer).

            // File references from task text get highest priority.
            anchors.extend(file_reference_anchors(map, task, limit));

            let mut queries = candidate_queries(task);
            if queries.is_empty() {
                queries.push(task.normalized.clone());
            }

            // Symbol search: specific identifiers matching task tokens.
            // These are the highest-signal anchors for any query whose
            // terms map to real code names.
            //
            // Single call across ALL tokens (2026-05-12): the previous
            // implementation looped per-token with `SYMBOLS_PER_TOKEN
            // = 1`, calling `symbol_search` independently for each
            // candidate token. With the new multi-signal scorer
            // (`symbol_search_multi`), per-token calls effectively
            // run the scorer in single-token mode — the compound
            // bonus (which fires when a symbol's name matches 2+
            // distinct tokens) never activates. Calling once with
            // the full token set unlocks the compound scoring:
            // `doViewUpdates` matching "viewing" + "viewed" via the
            // `view` stem scores higher than `Page::page()` matching
            // just one token.
            for hit in symbol_search_multi(map, &queries, limit) {
                anchors.push(Anchor::new(
                    AnchorKind::Symbol,
                    hit.id,
                    Some(hit.file),
                    hit.reason,
                ));
            }

            // Code-file matches: source files whose basename matches a
            // query token. Lower priority than symbols but higher than
            // broad areas — e.g. `watchlist.rs` for a query mentioning
            // "watchlist".
            if anchors.len() < limit {
                for query in &queries {
                    for anchor in code_file_anchors(map, query, limit.saturating_sub(anchors.len()))
                    {
                        if !anchors.contains(&anchor) {
                            anchors.push(anchor);
                        }
                        if anchors.len() == limit {
                            break;
                        }
                    }
                    if anchors.len() == limit {
                        break;
                    }
                }
            }

            // Config anchors (manifests, runtime configs) — kept in
            // the Unknown arm because queries like "where is X
            // configured" genuinely benefit. Lower priority than
            // symbols / code files.
            if anchors.len() < limit {
                for config in
                    config_anchors(map, task, &queries, limit.saturating_sub(anchors.len()))
                {
                    if !anchors.contains(&config) {
                        anchors.push(config);
                    }
                    if anchors.len() == limit {
                        break;
                    }
                }
            }

            // Areas LAST as fillers. Pre-fix this was the first call,
            // saturating the limit; now it only adds folder anchors
            // when budget remains. For a query like "Explain
            // includes/Page" with no symbol terms, areas will still
            // fully populate; for narrative queries, areas appear
            // alongside the specific anchors that should lead.
            if anchors.len() < limit {
                let wants_area = wants_area_anchor(task);
                anchors.extend(area_anchors(
                    map,
                    &queries,
                    wants_area,
                    limit.saturating_sub(anchors.len()),
                ));
            }
        }
    }

    let mut deduped = Vec::new();
    for anchor in anchors {
        if !deduped.contains(&anchor) {
            deduped.push(anchor);
        }
        if deduped.len() == limit {
            break;
        }
    }
    if matches!(task.kind, TaskKind::ExplainRepo) {
        deduped
    } else {
        filter_primary_area_anchors(map, deduped, limit)
    }
}
