//! Area and configuration anchors for explaining a repository.

use super::*;

pub fn resolve_anchors_redb(
    store: &ReadOnlyGraphStore,
    task: &TaskInput,
    limit: usize,
) -> Result<Vec<Anchor>, GraphStoreError> {
    let overview = store.overview_v2(anchor_overview_limits())?;
    let mut anchors = Vec::new();

    match task.kind {
        TaskKind::ExplainRepo => {
            if let Some(readme) = overview
                .files
                .iter()
                .find(|file| file.path.eq_ignore_ascii_case("README.md"))
                .or_else(|| {
                    overview.files.iter().find(|file| {
                        file.path
                            .rsplit('/')
                            .next()
                            .is_some_and(|name| name.eq_ignore_ascii_case("README.md"))
                    })
                })
            {
                anchors.push(Anchor::new(
                    AnchorKind::File,
                    &readme.path,
                    Some(&readme.path),
                    "repository readme",
                ));
            }
            anchors.extend(explain_repo_doc_anchors_redb(&overview, 1));
            anchors.extend(explain_repo_area_anchors_redb(&overview, 2));
            anchors.extend(explain_repo_entrypoint_anchors_redb(&overview, 1));
            anchors.extend(explain_repo_config_anchors_redb(&overview, 1));
        }
        TaskKind::NavigateConfigOwnership => {
            let queries = candidate_queries(task);
            anchors.extend(area_anchors_redb(&overview, &queries, true, 1));
            anchors.extend(navigation_config_anchors_redb(
                store, &overview, task, &queries, 1,
            )?);
            if anchors.len() < limit {
                for config in config_anchors_redb(
                    store,
                    &overview,
                    task,
                    &queries,
                    limit.saturating_sub(anchors.len()),
                )? {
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
            anchors.extend(file_reference_anchors_redb(&overview, task, limit));

            let mut queries = candidate_queries(task);
            if queries.is_empty() {
                queries.push(task.normalized.clone());
            }
            let prefix = if task.kind == TaskKind::TraceImpact {
                "impact symbol via "
            } else {
                "change symbol via "
            };
            for anchor in symbol_anchors_redb(store, &queries, limit, Some(prefix))? {
                anchors.push(anchor);
            }
            if anchors.len() < limit {
                for query in &queries {
                    for anchor in code_file_anchors_redb(
                        &overview,
                        query,
                        limit.saturating_sub(anchors.len()),
                    ) {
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
                anchors.extend(area_anchors_redb(
                    &overview,
                    &queries,
                    true,
                    limit.saturating_sub(anchors.len()),
                ));
            }
        }
        _ => {
            anchors.extend(file_reference_anchors_redb(&overview, task, limit));

            let mut queries = candidate_queries(task);
            if queries.is_empty() {
                queries.push(task.normalized.clone());
            }

            for anchor in symbol_anchors_redb(store, &queries, limit, None)? {
                anchors.push(anchor);
            }

            if anchors.len() < limit {
                for query in &queries {
                    for anchor in code_file_anchors_redb(
                        &overview,
                        query,
                        limit.saturating_sub(anchors.len()),
                    ) {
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

            if anchors.len() < limit {
                for config in config_anchors_redb(
                    store,
                    &overview,
                    task,
                    &queries,
                    limit.saturating_sub(anchors.len()),
                )? {
                    if !anchors.contains(&config) {
                        anchors.push(config);
                    }
                    if anchors.len() == limit {
                        break;
                    }
                }
            }

            if anchors.len() < limit {
                let wants_area = wants_area_anchor(task);
                anchors.extend(area_anchors_redb(
                    &overview,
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
        Ok(deduped)
    } else {
        filter_primary_area_anchors_redb(store, deduped, limit)
    }
}

fn anchor_overview_limits() -> OverviewV2Limits {
    OverviewV2Limits {
        area_limit: 100,
        directory_limit: 200,
        entrypoint_limit: 100,
        risk_limit: 100,
        file_limit: 2_000,
        function_limit: 2_000,
        class_limit: 1_000,
        doc_limit: 200,
        config_limit: 200,
        surface_limit: 1_000,
        unresolved_limit: 0,
    }
}
