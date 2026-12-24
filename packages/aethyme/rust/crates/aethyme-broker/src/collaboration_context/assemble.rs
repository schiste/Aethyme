//! Assembling one answer.

use super::*;

pub(super) fn retrieve_with(
    store: &mut CollaborationStore,
    query: &ContextQuery,
    visibility: &dyn Visibility,
    mut hooks: Hooks<'_>,
    use_cache: bool,
) -> Result<Answer, ContextError> {
    let _archive = archive_read(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)
        .map_err(crate::collaboration_archive::ArchiveError::from)?;
    query.budget.check()?;
    if query.scope.is_empty() {
        return Err(ContextError::EmptyScope);
    }
    if query.scope.len() > MAX_SCOPE_PATHS
        || query
            .scope
            .iter()
            .any(|path| path.len() > MAX_SCOPE_PATH_BYTES)
        || query.analysis.len() > MAX_ANALYSIS_ENVELOPES
    {
        return Err(ContextError::RequestTooLarge);
    }
    let mut scope = query.scope.clone();
    scope.sort();
    scope.dedup();
    for path in &scope {
        validate_scope_path(path)?;
    }
    ensure_revocation_triggers(store.read_connection())?;
    let now = crate::clock::epoch_ms();
    let unreadable: Vec<String> = refresh_index(store, now, &mut hooks)?
        .into_iter()
        .filter(|id| visibility.visible(id))
        .collect();
    let mut analysis = Vec::new();
    let mut scoped = Vec::with_capacity(query.analysis.len());
    let mut producer_statuses = Vec::with_capacity(query.analysis.len());
    for envelope in &query.analysis {
        let (checked, producer_status) =
            checked_analysis_envelope(store, envelope, query.source.as_ref());
        let bit = envelope_is_scoped(store, &checked, &scope)?;
        scoped.push(bit);
        producer_statuses.push(text(producer_status.as_str()));
        analysis.push(AnalysisSummary::of(&checked, query.source.as_ref(), bit));
    }
    let mut related_seen = 0;
    let mut related_truncated = false;
    for summary in &mut analysis {
        let keep = MAX_RELATED_PATHS.saturating_sub(related_seen);
        if summary.related.len() > keep {
            summary.related.truncate(keep);
            related_truncated = true;
        }
        related_seen += summary.related.len();
    }
    let related: Vec<(Vec<u8>, String)> = analysis
        .iter()
        .flat_map(|summary| summary.related.iter().cloned())
        .collect();
    let keys = dependency_keys(&scope, &related);
    (hooks.after_refresh)(store);
    let query_value = object(
        [
            Some((
                "scope",
                Value::Array(scope.iter().map(|path| path_value(path)).collect()),
            )),
            query
                .source
                .as_ref()
                .map(|source| ("source", text(source.as_str()))),
            Some((
                "analysis",
                Value::Array(
                    query
                        .analysis
                        .iter()
                        .map(|envelope| text(envelope.to_record().1.as_str()))
                        .collect(),
                ),
            )),
            Some(("analysis_producer_status", Value::Array(producer_statuses))),
            Some((
                "budget",
                object(vec![
                    ("max_items", integer(query.budget.max_items)),
                    ("max_brief_tokens", integer(query.budget.max_brief_tokens)),
                    ("max_matched_paths", integer(query.budget.max_matched_paths)),
                    ("max_bytes", integer(query.budget.max_bytes)),
                ]),
            )),
        ]
        .into_iter()
        .flatten()
        .collect(),
    );

    // One read transaction: postings, versions, candidates and provenance
    // all come from the same index state.
    let connection = store.read_connection();
    connection.execute_batch("BEGIN DEFERRED")?;
    let read = (|| -> Result<_, ContextError> {
        let mut by_key: BTreeMap<Vec<u8>, BTreeSet<Posted>> = BTreeMap::new();
        let mut statement = connection.prepare(&format!(
            "SELECT p.lineage_record_id, i.brief_record_id,
                    (SELECT CASE WHEN count(*) > count(r.until_ms) THEN NULL ELSE max(r.until_ms) END
                     FROM retention_roots r
                     WHERE r.lineage_record_id = p.lineage_record_id AND r.kind = 'contribution'
                       AND r.released_ms IS NULL AND (r.until_ms IS NULL OR r.until_ms > ?2))
             FROM context_postings p JOIN context_indexed i USING (lineage_record_id)
             WHERE p.key = ?3 AND {}",
            LIVE.replace("?1", "p.lineage_record_id")
        ))?;
        for key in &keys {
            let posted: BTreeSet<Posted> = statement
                .query_map(rusqlite::params![None::<i64>, now, key], |row| {
                    Ok(Posted {
                        id: row.get(0)?,
                        brief: row.get(1)?,
                        until_ms: row.get(2)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .filter(|posted| visibility.visible(&posted.id))
                .collect();
            by_key.insert(key.clone(), posted);
        }
        // The broad-risk bucket: not a match reason, but every answer
        // depends on its version (#662).
        let broad: BTreeSet<Posted> = statement
            .query_map(
                rusqlite::params![None::<i64>, now, vec![TAG_BROAD]],
                |row| {
                    Ok(Posted {
                        id: row.get(0)?,
                        brief: row.get(1)?,
                        until_ms: row.get(2)?,
                    })
                },
            )?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|posted| visibility.visible(&posted.id))
            .collect();
        let (cache_key, dependencies) = cache_key_of(
            CACHE_FORMAT,
            &query_value,
            &scoped,
            &by_key,
            &broad,
            &unreadable,
            visibility,
        );
        // The generation the answer is computed at, for its provenance.
        let computed_generation = generation(connection)?;
        if use_cache && let Some(hit) = lookup(connection, &cache_key, visibility, now)? {
            return Ok(Read::Hit(hit));
        }
        // Cap the candidates read in detail. They are pre-ranked on the
        // strongest key kind they matched and how many such keys, which is
        // what selection ranks on for all but same-directory matches; the
        // cut is reported, so the result is never complete when it happens.
        let scope_paths: BTreeSet<Vec<u8>> =
            scope.iter().map(|path| posting(TAG_PATH, path)).collect();
        let mut strength: BTreeMap<&str, (u8, usize)> = BTreeMap::new();
        for (key, posted) in &by_key {
            let kind = match key[0] {
                TAG_PATH if scope_paths.contains(key) => 0,
                TAG_REF => 1,
                TAG_PATH => 2,
                _ => 3,
            };
            for entry in posted {
                let best = strength.entry(entry.id.as_str()).or_insert((kind, 0));
                if kind < best.0 {
                    *best = (kind, 0);
                }
                if kind == best.0 {
                    best.1 += 1;
                }
            }
        }
        let mut ranked: Vec<(&str, (u8, usize))> = strength.into_iter().collect();
        ranked.sort_by(|a, b| {
            (a.1.0, std::cmp::Reverse(a.1.1), a.0).cmp(&(b.1.0, std::cmp::Reverse(b.1.1), b.0))
        });
        let candidates_truncated = ranked.len() > candidate_limit();
        let chosen: Vec<String> = ranked
            .into_iter()
            .take(candidate_limit())
            .map(|(id, _)| id.to_string())
            .collect();
        let briefs_by_id: BTreeMap<&str, Option<&String>> = by_key
            .values()
            .flatten()
            .map(|posted| (posted.id.as_str(), posted.brief.as_ref()))
            .collect();
        let mut details = Vec::new();
        let mut stale_index = Vec::new();
        for id in &chosen {
            let changed: Vec<Vec<u8>> = connection
                .prepare_cached(
                    "SELECT key FROM context_postings WHERE lineage_record_id = ?1
                     AND substr(key, 1, 1) = ?2 ORDER BY key",
                )?
                .query_map((id, vec![TAG_PATH]), |row| row.get::<_, Vec<u8>>(0))?
                .map(|key| key.map(|key| key[1..].to_vec()))
                .collect::<Result<_, _>>()?;
            let Some(provenance) = connection
                .query_row(
                    "SELECT rowid, base_snapshot, result_snapshot, receipt_record_id, durability
                     FROM capture_receipts WHERE lineage_record_id = ?1
                     ORDER BY rowid LIMIT 1",
                    [id],
                    |row| {
                        Ok(Provenance {
                            seq: row.get(0)?,
                            base: row.get(1)?,
                            result: row.get(2)?,
                            receipt: row.get(3)?,
                            durability: row.get(4)?,
                            until_ms: None,
                        })
                    },
                )
                .optional()?
            else {
                stale_index.push(id.clone());
                continue;
            };
            let until = by_key
                .values()
                .flatten()
                .find(|posted| &posted.id == id)
                .and_then(|posted| posted.until_ms);
            // The brief the index was built with must still be the attached
            // one; otherwise this contribution is reported, not guessed at.
            let brief = match briefs_by_id.get(id.as_str()).copied().flatten() {
                None => None,
                Some(brief) => match connection
                    .query_row(
                        "SELECT brief_sha256 FROM contribution_briefs
                         WHERE lineage_record_id = ?1 AND brief_record_id = ?2",
                        [id, brief],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()?
                {
                    Some(sha) => Some((brief.clone(), sha)),
                    None => {
                        stale_index.push(id.clone());
                        continue;
                    }
                },
            };
            details.push((
                id.clone(),
                changed,
                Provenance {
                    until_ms: until,
                    ..provenance
                },
                brief,
            ));
        }
        Ok(Read::Fresh {
            details,
            stale_index,
            candidates_truncated,
            cache_key,
            dependencies,
            broad_risk: broad.len(),
            generation: computed_generation,
            revocation: reader_revocation(connection, visibility.name())?,
        })
    })();
    connection.execute_batch("COMMIT")?;
    let (
        details,
        stale_index,
        candidates_truncated,
        cache_key,
        dependencies,
        broad_risk,
        computed_generation,
        computed_revocation,
    ) = match read? {
        Read::Hit(hit) => {
            touch(store, &hit.cache_key, now)?;
            return Ok(Answer::Cached(hit));
        }
        Read::Fresh {
            details,
            stale_index,
            candidates_truncated,
            cache_key,
            dependencies,
            broad_risk,
            generation,
            revocation,
        } => (
            details,
            stale_index,
            candidates_truncated,
            cache_key,
            dependencies,
            broad_risk,
            generation,
            revocation,
        ),
    };
    let raced = !stale_index.is_empty();

    // Briefs are immutable objects named by their record; read them once.
    // One that cannot be read makes its contribution a gap.
    let mut briefs: BTreeMap<String, (Brief, Value)> = BTreeMap::new();
    let mut unreadable = unreadable.clone();
    unreadable.extend(stale_index);
    let mut brief_lost = false;
    let mut kept = Vec::new();
    for detail in details {
        if let Some((id, sha)) = &detail.3
            && !briefs.contains_key(id)
        {
            match read_brief(store, sha)? {
                Some(read) => {
                    briefs.insert(id.clone(), read);
                }
                None => {
                    unreadable.push(detail.0.clone());
                    brief_lost = true;
                    continue;
                }
            }
        }
        kept.push(detail);
    }
    let details = kept;
    unreadable.sort();
    unreadable.dedup();

    let candidates: Vec<Candidate> = details
        .iter()
        .map(|(id, changed, provenance, brief)| Candidate {
            id: id.clone(),
            seq: provenance.seq,
            changed: changed.clone(),
            brief: brief.as_ref().map(|(brief, _)| {
                let (brief, _) = &briefs[brief];
                CandidateBrief {
                    tokens: brief.token_count(),
                    scope_refs: brief
                        .decisions
                        .iter()
                        .map(|decision| decision.scope_ref.clone())
                        .collect(),
                }
            }),
            visible: true,
        })
        .collect();
    let mut selection = select(
        &SelectionQuery {
            scope: scope.clone(),
            has_source: query.source.is_some(),
            analysis,
            budget: query.budget,
            unreadable: unreadable.clone(),
            related_truncated,
            candidates_truncated,
        },
        &candidates,
    );

    // The dependency list itself stays out of the record: it can be long,
    // and the key already commits to it.
    let cache = object(vec![
        ("key", text(&cache_key)),
        ("visibility_epoch", text(&visibility.epoch().to_string())),
        ("dependencies", integer(dependencies)),
        ("broad_risk", integer(broad_risk)),
    ]);

    let item_value = |selected: &Selected| -> Value {
        let (id, _, provenance, brief) = &details[selected.candidate];
        let mut members = vec![
            ("rank", integer(selected.rank)),
            ("contribution", text(id)),
            ("base", text(&provenance.base)),
            ("result", text(&provenance.result)),
            ("receipt", text(&provenance.receipt)),
            ("durability", text(&provenance.durability)),
            (
                "retention",
                match provenance.until_ms {
                    None => object(vec![("until", text("released"))]),
                    Some(ms) => object(vec![("until_ms", Value::Integer(ms))]),
                },
            ),
            // Local v0 cannot see whether a provider accepted it (L7).
            ("acceptance", text("unknown")),
            (
                "reasons",
                Value::Array(
                    selected
                        .reasons
                        .iter()
                        .map(|reason| {
                            let values = reason
                                .values
                                .iter()
                                .map(|value| match value {
                                    ReasonValue::Path(path) => path_value(path),
                                    ReasonValue::ScopeRef(reference) => text(reference),
                                    ReasonValue::Edge(path, edge) => object(vec![
                                        ("path", path_value(path)),
                                        ("edge", text(edge)),
                                    ]),
                                })
                                .collect();
                            object(vec![
                                ("kind", text(reason.kind.as_str())),
                                ("values", Value::Array(values)),
                                ("total", integer(reason.total)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ];
        if let Some(source) = &query.source {
            let applicability = if provenance.result == source.as_str() {
                "in_source"
            } else if provenance.base == source.as_str() {
                "same_base"
            } else {
                "other_base"
            };
            members.push(("applicability", text(applicability)));
        }
        match (brief, selected.brief_included) {
            (Some((id, _)), Some(true)) => {
                let (brief, content) = &briefs[id];
                members.push((
                    "brief",
                    object(vec![
                        ("record", text(id)),
                        ("tokens", integer(brief.token_count())),
                        ("role", text(BRIEF_ROLE)),
                        ("content", content.clone()),
                    ]),
                ));
            }
            (Some((id, _)), Some(false)) => {
                members.push((
                    "brief_omitted",
                    object(vec![("record", text(id)), ("reason", text("brief_tokens"))]),
                ));
            }
            _ => {}
        }
        object(members)
    };

    // Encode; drop items from the end until the byte budget holds. Each
    // dropped item is still counted in `matched`. If even the empty result
    // does not fit, the request is refused: a budget is never exceeded.
    loop {
        let items: Vec<Value> = selection.items.iter().map(&item_value).collect();
        let mut members = vec![
            ("schema", text(CONTEXT_SCHEMA_NAME)),
            ("query", query_value.clone()),
            ("authority", text(CONTEXT_AUTHORITY)),
            ("visibility", text(visibility.name())),
            ("coverage", text(selection.coverage())),
            ("limits", text(selection.limits())),
            (
                "limit_detail",
                object(vec![
                    ("matched", integer(selection.matched)),
                    ("returned", integer(selection.items.len())),
                    ("brief_tokens", integer(selection.brief_tokens)),
                    (
                        "truncated_by",
                        Value::Array(selection.truncated_by.iter().map(|cut| text(cut)).collect()),
                    ),
                ]),
            ),
            ("items", Value::Array(items)),
            ("cache", cache.clone()),
        ];
        if let Some(freshness) = selection.freshness() {
            members.push(("freshness", text(freshness)));
        }
        if !selection.gaps.is_empty() {
            members.push((
                "gaps",
                Value::Array(selection.gaps.iter().map(|gap| text(gap)).collect()),
            ));
        }
        let bytes = object(members).to_canonical_bytes();
        if bytes.len() <= query.budget.max_bytes {
            let id = Record::decode(&bytes, &[&CONTEXT_SCHEMA])
                .expect("a context result encodes to a valid record")
                .id();
            let contributions = selection
                .items
                .iter()
                .map(|selected| details[selected.candidate].0.clone())
                .collect();
            let cacheable = !raced && !brief_lost;
            // Each returned contribution with the brief this answer used: a
            // row is stored only if they are all still so when it is written.
            let members: Vec<(String, Option<String>)> = selection
                .items
                .iter()
                .map(|selected| {
                    let (id, _, _, brief) = &details[selected.candidate];
                    (id.clone(), brief.as_ref().map(|(brief, _)| brief.clone()))
                })
                .collect();
            let context = ContributionContext {
                record: bytes,
                id,
                cache_key,
                selection,
                contributions,
                cacheable,
            };
            if use_cache && cacheable {
                (hooks.before_store)(store);
            }
            let stored = use_cache
                && cacheable
                && store_answer(
                    store,
                    &context,
                    &members,
                    visibility,
                    now,
                    computed_generation,
                    &computed_revocation,
                )?;
            return Ok(Answer::Fresh { context, stored });
        }
        let Some(dropped) = selection.items.pop() else {
            return Err(ContextError::BudgetTooSmall {
                needed: bytes.len(),
                max_bytes: query.budget.max_bytes,
            });
        };
        if dropped.brief_included == Some(true)
            && let Some((id, _)) = &details[dropped.candidate].3
        {
            selection.brief_tokens -= briefs[id].0.token_count();
        }
        selection.truncated_by.insert("bytes");
    }
}
