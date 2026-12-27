//! Encoding that context.

use super::*;

pub(super) fn encode_context(
    query: &ContextQuery,
    visibility: &dyn Visibility,
    query_value: &Value,
    cache_key: &str,
    resolved: &[ResolvedContributionRevision],
    mut selection: Selection,
) -> Result<ContributionContext, ContextError> {
    let available: BTreeSet<_> = resolved.iter().map(|r| r.record_id().clone()).collect();
    loop {
        // Byte budgeting may remove items on the next iteration. Recompute
        // dependency gaps solely from the items in the response being encoded.
        selection.gaps.retain(|gap| {
            !gap.starts_with("missing_prerequisite:")
                && !gap.starts_with("prerequisite_not_returned:")
        });
        let returned: BTreeSet<RecordId> = selection
            .items
            .iter()
            .map(|item| resolved[item.candidate].record_id().clone())
            .collect();
        for item in &selection.items {
            for prerequisite in resolved[item.candidate].revision().depends_on() {
                if !available.contains(prerequisite) {
                    selection
                        .gaps
                        .insert(format!("missing_prerequisite:{prerequisite}"));
                }
                if !returned.contains(prerequisite) {
                    selection
                        .gaps
                        .insert(format!("prerequisite_not_returned:{prerequisite}"));
                }
            }
        }
        let items = selection
            .items
            .iter()
            .map(|selected| {
                let resolved = &resolved[selected.candidate];
                let revision = resolved.revision();
                let mut fields = vec![
                    ("rank", integer(selected.rank)),
                    ("contribution", text(revision.contribution_id().as_str())),
                    ("contribution_revision", text(resolved.record_id().as_str())),
                    ("revision_object", text(&resolved.object_digest().hex())),
                    ("capture", text(resolved.capture_record_id().as_str())),
                    ("base", text(revision.base().as_str())),
                    ("result", text(revision.result().as_str())),
                    ("acceptance", text("unknown")),
                    (
                        "depends_on",
                        Value::Array(
                            revision
                                .depends_on()
                                .iter()
                                .map(|id| text(id.as_str()))
                                .collect(),
                        ),
                    ),
                    (
                        "reasons",
                        Value::Array(
                            selected
                                .reasons
                                .iter()
                                .map(|reason| {
                                    object(vec![
                                        ("kind", text(reason.kind.as_str())),
                                        ("total", integer(reason.total)),
                                        (
                                            "values",
                                            Value::Array(
                                                reason
                                                    .values
                                                    .iter()
                                                    .map(|value| match value {
                                                        ReasonValue::Path(path) => path_value(path),
                                                        ReasonValue::ScopeRef(reference) => {
                                                            text(reference)
                                                        }
                                                        ReasonValue::Edge(path, edge) => {
                                                            object(vec![
                                                                ("path", path_value(path)),
                                                                ("edge", text(edge)),
                                                            ])
                                                        }
                                                    })
                                                    .collect(),
                                            ),
                                        ),
                                    ])
                                })
                                .collect(),
                        ),
                    ),
                ];
                if let Some(source) = &query.source {
                    fields.push((
                        "applicability",
                        text(if source == revision.result() {
                            "in_source"
                        } else if source == revision.base() {
                            "same_base"
                        } else {
                            "other_base"
                        }),
                    ));
                }
                if let (Some(brief), Some(reference)) = (resolved.brief(), revision.brief()) {
                    if selected.brief_included == Some(true) {
                        let content = canonical_json::parse(
                            resolved
                                .brief_record_bytes()
                                .expect("validated exact Brief bytes"),
                        )
                        .expect("validated Brief encodes canonical JSON");
                        fields.push((
                            "brief",
                            object(vec![
                                ("record", text(reference.record_id.as_str())),
                                ("object", text(&reference.object_sha256)),
                                ("tokens", integer(brief.token_count())),
                                ("role", text(BRIEF_ROLE)),
                                ("content", content),
                            ]),
                        ));
                    } else {
                        fields.push((
                            "brief_omitted",
                            object(vec![
                                ("record", text(reference.record_id.as_str())),
                                ("reason", text("brief_tokens")),
                            ]),
                        ));
                    }
                }
                object(fields)
            })
            .collect();
        let mut fields = vec![
            ("schema", text(CONTEXT_SCHEMA_NAME)),
            ("query", query_value.clone()),
            ("authority", text(CONTEXT_AUTHORITY)),
            ("visibility", text(visibility.name())),
            ("coverage", text(selection.coverage())),
            ("limits", text(selection.limits())),
            (
                "gaps",
                Value::Array(selection.gaps.iter().map(|gap| text(gap)).collect()),
            ),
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
            (
                "cache",
                object(vec![
                    ("key", text(cache_key)),
                    ("stored", Value::Bool(false)),
                ]),
            ),
        ];
        if let Some(freshness) = selection.freshness() {
            fields.push(("freshness", text(freshness)));
        }
        let record = object(fields).to_canonical_bytes();
        if record.len() <= query.budget.max_bytes {
            let id = Record::decode(&record, &[&CONTEXT_SCHEMA])
                .expect("context matches its schema")
                .id();
            let contributions = selection
                .items
                .iter()
                .map(|selected| {
                    resolved[selected.candidate]
                        .record_id()
                        .as_str()
                        .to_string()
                })
                .collect();
            return Ok(ContributionContext {
                record,
                id,
                cache_key: cache_key.to_string(),
                selection,
                contributions,
                cacheable: false,
            });
        }
        let Some(dropped) = selection.items.pop() else {
            return Err(ContextError::BudgetTooSmall {
                needed: record.len(),
                max_bytes: query.budget.max_bytes,
            });
        };
        if dropped.brief_included == Some(true) {
            selection.brief_tokens -= resolved[dropped.candidate]
                .brief()
                .expect("included brief")
                .token_count();
        }
        selection.truncated_by.insert("bytes");
    }
}
