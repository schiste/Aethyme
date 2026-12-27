//! Task anchor and usage-boundary candidates.

use super::*;

pub(in crate::store::redb::graph_store) fn symbols_matching_from<D: ReadableDatabase>(
    db: &D,
    query: &str,
    options: SymbolMatchOptions,
) -> Result<Vec<SymbolCandidate>, GraphStoreError> {
    let trimmed = query.trim();
    let normalized = symbol_index_key(trimmed);
    let tokens = symbol_query_tokens(trimmed);
    let index_variants = symbol_query_index_variants(trimmed, &tokens);
    if normalized.is_empty() || options.limit == 0 {
        return Ok(Vec::new());
    }

    let mut candidates = BTreeMap::new();
    let txn = db.begin_read()?;

    for variant in &index_variants {
        add_symbol_candidates_for_ids(
            &txn,
            collect_symbol_ids_for_exact_name(db, variant)?,
            &mut candidates,
            SymbolMatchSignals {
                case_insensitive: true,
                ..SymbolMatchSignals::default()
            },
            &options,
        )?;
        add_symbol_candidates_for_ids(
            &txn,
            collect_symbol_ids_for_name_prefix(db, variant, options.limit.saturating_mul(2))?,
            &mut candidates,
            SymbolMatchSignals {
                prefix: true,
                ..SymbolMatchSignals::default()
            },
            &options,
        )?;
    }

    for token in &tokens {
        add_symbol_candidates_for_ids(
            &txn,
            collect_symbol_ids_for_component(db, token, options.limit.saturating_mul(2))?,
            &mut candidates,
            SymbolMatchSignals {
                component: true,
                ..SymbolMatchSignals::default()
            },
            &options,
        )?;
        if let Some(stem) = stem_prefix(token) {
            add_symbol_candidates_for_ids(
                &txn,
                collect_symbol_ids_for_component_prefix(
                    db,
                    &stem,
                    options.limit.saturating_mul(3),
                )?,
                &mut candidates,
                SymbolMatchSignals {
                    component: true,
                    ..SymbolMatchSignals::default()
                },
                &options,
            )?;
        }
        add_symbol_candidates_for_ids(
            &txn,
            collect_symbol_ids_for_path_component(db, token, options.limit.saturating_mul(3))?,
            &mut candidates,
            SymbolMatchSignals {
                path: true,
                ..SymbolMatchSignals::default()
            },
            &options,
        )?;
        if let Some(stem) = stem_prefix(token) {
            add_symbol_candidates_for_ids(
                &txn,
                collect_symbol_ids_for_path_component_prefix(
                    db,
                    &stem,
                    options.limit.saturating_mul(3),
                )?,
                &mut candidates,
                SymbolMatchSignals {
                    path: true,
                    ..SymbolMatchSignals::default()
                },
                &options,
            )?;
        }
    }

    let path_ids =
        ids_under_path_limited_from(db, NODES_BY_PATH, trimmed, options.limit.saturating_mul(3))?
            .into_iter()
            .collect::<BTreeSet<_>>();
    add_symbol_candidates_for_ids(
        &txn,
        path_ids,
        &mut candidates,
        SymbolMatchSignals {
            path: true,
            ..SymbolMatchSignals::default()
        },
        &options,
    )?;

    let areas = list_areas_from(db, None)?;
    for area in &areas {
        let area_name = symbol_index_key(&area.name);
        let area_path = symbol_index_key(&area.path_prefix);
        let area_matches = index_variants.iter().any(|variant| {
            area_name == *variant
                || area_name.starts_with(variant)
                || area_path == *variant
                || area_path.starts_with(variant)
                || area_path.contains(variant)
        }) || tokens.iter().any(|token| {
            token.len() >= MIN_STEM_LEN && (area_name.contains(token) || area_path.contains(token))
        }) || area.id.eq_ignore_ascii_case(trimmed);

        if area_matches {
            let area_ids = ids_under_path_limited_from(
                db,
                NODES_BY_PATH,
                &area.path_prefix,
                options.limit.saturating_mul(3),
            )?
            .into_iter()
            .collect::<BTreeSet<_>>();
            add_symbol_candidates_for_ids(
                &txn,
                area_ids,
                &mut candidates,
                SymbolMatchSignals {
                    area: true,
                    ..SymbolMatchSignals::default()
                },
                &options,
            )?;
        }
    }

    let area_names = areas
        .into_iter()
        .map(|area| (area.id, area.name.to_ascii_lowercase()))
        .collect::<BTreeMap<_, _>>();
    let mut out = candidates.into_values().collect::<Vec<_>>();
    for candidate in &mut out {
        let area_name = candidate
            .symbol
            .area_id
            .as_ref()
            .and_then(|area_id| area_names.get(area_id).map(String::as_str));
        let (rank, signals) = score_symbol_candidate(
            &candidate.symbol,
            trimmed,
            &tokens,
            area_name,
            candidate.signals,
        );
        candidate.rank = rank;
        candidate.signals = signals;
    }
    out.sort_by(|left, right| {
        right
            .rank
            .cmp(&left.rank)
            .then_with(|| right.signals.exact.cmp(&left.signals.exact))
            .then_with(|| {
                right
                    .signals
                    .case_insensitive
                    .cmp(&left.signals.case_insensitive)
            })
            .then_with(|| right.signals.prefix.cmp(&left.signals.prefix))
            .then_with(|| right.signals.component.cmp(&left.signals.component))
            .then_with(|| right.signals.path.cmp(&left.signals.path))
            .then_with(|| right.signals.area.cmp(&left.signals.area))
            .then_with(|| right.signals.basename.cmp(&left.signals.basename))
            .then_with(|| {
                right
                    .signals
                    .signal_count()
                    .cmp(&left.signals.signal_count())
            })
            .then_with(|| left.symbol.path.cmp(&right.symbol.path))
            .then_with(|| left.symbol.line.cmp(&right.symbol.line))
            .then_with(|| left.symbol.name.cmp(&right.symbol.name))
            .then_with(|| left.symbol.id.cmp(&right.symbol.id))
    });
    out.truncate(options.limit);
    Ok(out)
}
