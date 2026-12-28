//! Encoding the result within its byte budget.

use super::*;

/// What an item is rendered from.
pub(super) struct ItemSources<'a> {
    pub(super) details: &'a [Detail],
    pub(super) briefs: &'a BTreeMap<String, (Brief, Value)>,
    pub(super) source: Option<&'a SourceSnapshotId>,
}

/// Encode; drop items from the end until the byte budget holds. Each
/// dropped item is still counted in `matched`. If even the empty result
/// does not fit, the request is refused: a budget is never exceeded.
pub(super) fn encode_within_budget(
    sources: &ItemSources<'_>,
    query_value: &Value,
    cache: &Value,
    reader: &str,
    max_bytes: usize,
    mut selection: Selection,
) -> Result<(Vec<u8>, Selection), ContextError> {
    let ItemSources {
        details, briefs, ..
    } = *sources;
    loop {
        let items: Vec<Value> = selection
            .items
            .iter()
            .map(|selected| item_value(sources, selected))
            .collect();
        let mut members = vec![
            ("schema", text(CONTEXT_SCHEMA_NAME)),
            ("query", query_value.clone()),
            ("authority", text(CONTEXT_AUTHORITY)),
            ("visibility", text(reader)),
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
        if bytes.len() <= max_bytes {
            return Ok((bytes, selection));
        }
        let Some(dropped) = selection.items.pop() else {
            return Err(ContextError::BudgetTooSmall {
                needed: bytes.len(),
                max_bytes,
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

fn item_value(sources: &ItemSources<'_>, selected: &Selected) -> Value {
    let (id, _, provenance, brief) = &sources.details[selected.candidate];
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
            Value::Array(selected.reasons.iter().map(reason_value).collect()),
        ),
    ];
    if let Some(source) = sources.source {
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
            let (brief, content) = &sources.briefs[id];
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
}

fn reason_value(reason: &Reason) -> Value {
    let values = reason
        .values
        .iter()
        .map(|value| match value {
            ReasonValue::Path(path) => path_value(path),
            ReasonValue::ScopeRef(reference) => text(reference),
            ReasonValue::Edge(path, edge) => {
                object(vec![("path", path_value(path)), ("edge", text(edge))])
            }
        })
        .collect();
    object(vec![
        ("kind", text(reason.kind.as_str())),
        ("values", Value::Array(values)),
        ("total", integer(reason.total)),
    ])
}
