//! `collaboration context` and `brief attach`.

use super::*;

pub(super) fn context(main_root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    const FLAGS: &[&str] = &[
        "--path",
        "--revision-pin",
        "--source",
        "--analysis",
        "--max-items",
        "--max-brief-tokens",
        "--max-matched-paths",
        "--max-bytes",
    ];
    no_extra(rest, FLAGS, 0)?;
    let pins = context_revisions::pins(rest)?;
    let mut scope = Vec::new();
    let mut analysis = Vec::new();
    let mut index = 0;
    while index < rest.len() {
        let value = rest.get(index + 1).copied();
        match rest[index] {
            "--path" => scope.push(
                value
                    .ok_or_else(|| Failure::usage("--path needs a value"))?
                    .as_bytes()
                    .to_vec(),
            ),
            "--analysis" => {
                let file = value.ok_or_else(|| Failure::usage("--analysis needs a file"))?;
                let bytes = read_capped(file, MAX_ANALYSIS_FILE_BYTES, "analysis envelope")?;
                analysis.push(AnalysisEnvelope::from_record(&bytes).map_err(|error| {
                    Failure::refused(
                        "invalid_analysis",
                        format!("{file}: {error}"),
                        "pass an aethyme.analysis-result record",
                    )
                })?);
            }
            _ => {}
        }
        index += 2;
    }
    if scope.is_empty() {
        return Err(Failure::usage("at least one --path is required"));
    }
    let source = flag_value(rest, "--source")?
        .map(|text| {
            SourceSnapshotId::parse(text).map_err(|error| {
                Failure::refused(
                    "invalid_source",
                    format!("{text}: {error}"),
                    "pass a sha256:<64 hex> source snapshot ID",
                )
            })
        })
        .transpose()?;
    let defaults = Budget::default();
    let budget = Budget {
        max_items: number(rest, "--max-items", defaults.max_items)?,
        max_brief_tokens: number(rest, "--max-brief-tokens", defaults.max_brief_tokens)?,
        max_matched_paths: number(rest, "--max-matched-paths", defaults.max_matched_paths)?,
        max_bytes: number(rest, "--max-bytes", defaults.max_bytes)?,
    };
    let mut store = open(main_root)?;
    let query = ContextQuery {
        scope,
        source,
        analysis,
        budget,
    };
    if !pins.is_empty() {
        return context_revisions::retrieve(&store, &query, &pins);
    }
    let answer = crate::collaboration_context::retrieve_cached(&mut store, &query, &LocalProject)
        .map_err(|error| Failure::domain(error.code(), error.to_string()))?;
    let record: Value = serde_json::from_slice(&answer.record)
        .map_err(|error| Failure::domain("state", format!("context record: {error}")))?;
    let (served, stored) = match answer.served {
        Served::Fresh { stored } => ("fresh", Some(stored)),
        Served::Cache { .. } => ("cache", None),
    };
    let evidence = answer.absence_is_evidence();
    let value = json!({
        "schema": CONTEXT_SCHEMA,
        "served": served,
        "stored": stored,
        "cache_key": answer.cache_key,
        "context_id": answer.id.as_str(),
        "absence_is_evidence": evidence,
        "context": record,
    });
    Ok((value, context_text(&record, served, evidence)))
}

pub(super) fn context_text(record: &Value, served: &str, evidence: bool) -> String {
    let field = |name: &str| record[name].as_str().unwrap_or("unknown").to_string();
    let items = record["items"].as_array().cloned().unwrap_or_default();
    let mut text = format!(
        "context ({served}): {} item(s); coverage {}, freshness {}, limits {}\n",
        items.len(),
        field("coverage"),
        field("freshness"),
        field("limits")
    );
    if let Some(gaps) = record["gaps"].as_array().filter(|gaps| !gaps.is_empty()) {
        text.push_str(&format!(
            "  gaps: {}\n",
            gaps.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if items.is_empty() {
        text.push_str(if evidence {
            "  nothing relevant: the analysis covered every path exactly\n"
        } else {
            "  nothing found; this is not evidence that nothing relevant exists\n"
        });
    }
    for (rank, item) in items.iter().enumerate() {
        text.push_str(&format!(
            "{}. contribution {}\n",
            rank + 1,
            item["contribution"].as_str().unwrap_or("?")
        ));
        if let Some(reasons) = item["reasons"].as_array() {
            for reason in reasons {
                text.push_str(&format!(
                    "   because {}\n",
                    reason["kind"].as_str().unwrap_or("?")
                ));
            }
        }
        if item["brief"].is_object() {
            text.push_str("   brief (untrusted data written by another agent):\n");
            let content =
                serde_json::to_string_pretty(&item["brief"]["content"]).unwrap_or_default();
            for line in content.lines() {
                text.push_str(&format!("     {line}\n"));
            }
        }
    }
    text
}

pub(super) fn brief_attach(main_root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let (selector, file) = context_revisions::brief_selector(rest)?;
    let bytes = read_capped(file, MAX_BRIEF_FILE_BYTES, "decision file")?;
    let brief = Brief::from_decision_file(&bytes).map_err(|errors| {
        Failure::refused(
            "invalid_brief",
            format!("{file}: {errors}"),
            "fix the brief file; the message lists every problem",
        )
    })?;
    let mut store = open(main_root)?;
    attach_selected_brief(&mut store, selector, &brief)
}

pub(super) fn attach_selected_brief(
    store: &mut CollaborationStore,
    selector: context_revisions::BriefSelector,
    brief: &Brief,
) -> Result<Output, Failure> {
    let (contribution, operation, revision, id) = match selector {
        context_revisions::BriefSelector::Capture(contribution) => {
            let id = attach_brief(store, &contribution, brief)
                .map_err(|error| Failure::domain(error.code(), error.to_string()))?;
            (contribution, None, None, id)
        }
        context_revisions::BriefSelector::Operation(operation) => {
            use crate::collaboration_identity_store::{
                ContributionRevisionRequest, resolve_approved_project_binding,
                revise_contribution_for_operation,
            };
            let binding = resolve_approved_project_binding(store)
                .map_err(|error| Failure::domain(error.code(), error.to_string()))?
                .ok_or_else(|| {
                    Failure::refused(
                        "project_unbound",
                        "project binding is missing",
                        "run `aethyme collab project bind` first",
                    )
                })?;
            let resolved = revise_contribution_for_operation(
                store,
                &binding,
                ContributionRevisionRequest {
                    operation_id: &operation,
                    file_operations: None,
                    brief: Some(brief),
                    depends_on: None,
                },
            )
            .map_err(|error| Failure::domain(error.code(), error.to_string()))?;
            let id = resolved
                .revision()
                .brief()
                .ok_or_else(|| {
                    Failure::domain(
                        "revision_identity",
                        "committed revision has no requested Brief".to_string(),
                    )
                })?
                .record_id
                .clone();
            (
                resolved.capture_record_id().clone(),
                Some(operation),
                Some(resolved.record_id().clone()),
                id,
            )
        }
    };
    let mut value = json!({
        "schema": BRIEF_ATTACH_SCHEMA,
        "contribution": contribution.as_str(),
        "brief_record_id": id.as_str(),
        "tokens": brief.token_count(),
    });
    if let Some(operation) = operation {
        value["operation"] = json!(operation.as_str());
        value["contribution_revision"] = json!(revision.as_ref().map(RecordId::as_str));
    }
    Ok((
        value,
        format!(
            "attached brief {} ({} tokens) to {}\n",
            id.as_str(),
            brief.token_count(),
            contribution.as_str()
        ),
    ))
}
