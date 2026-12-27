//! Run curation in the clone: preview, then apply there so the result can be
//! compared record by record before anything leaves it.
use super::*;
use crate::knowledge_service::curate;

pub(super) fn build(
    clone: &Path,
    base: &store::Snapshot,
    selection: &Value,
    report: &Value,
    sources: &mut curate::source::Sources,
) -> Result<Value, Refusal> {
    let held: std::collections::BTreeSet<String> = report["needs_decision"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|record| record["id"].as_str().map(str::to_owned))
        .collect();
    let mut run = |selection: &Value, token: &str| -> Result<Value, &'static str> {
        let mut parsed: curate::Selection =
            serde_json::from_value(selection.clone()).map_err(|_| "invalid")?;
        parsed.held.clone_from(&held);
        parsed.publishing = true;
        curate::run_reading(clone, base, parsed, token, sources)
    };
    let refused = |status: &'static str| -> Refusal {
        let detail = match status {
            "unchanged" => "Every selected passage already matches the catalogue.",
            "denied" => "A domain's policy differs from the public one curation writes.",
            _ => {
                "Curation refused the selection. Commit every selected file; each passage is 1 to 80 lines of a tracked .md file, at most 4096 bytes."
            }
        };
        (status, detail)
    };
    let mut reply = run(selection, "preview").map_err(refused)?;
    // The new IDs make the file longer, and the next publish has to read it.
    let written = serde_json::to_vec_pretty(&reply["result"]["selection"])
        .map_or(usize::MAX, |bytes| bytes.len() + 1);
    let what = "bytes selection.json would have with its IDs";
    let action = "Select fewer passages or shorten titles and references.";
    limits::check(what, written, limits::PUBLISH_BYTES, action).map_err(refused)?;
    let candidate = reply["result"]["candidate_revision"].clone();
    let applied = run(
        &reply["result"]["selection"],
        candidate.as_str().unwrap_or_default(),
    )
    .map_err(refused)?;
    keeps_approvals(clone, base)?;
    reply["result"]["diff"] = applied["result"]["diff"].clone();
    for field in ["moved", "needs_decision"] {
        reply["result"][field] = report[field].clone();
    }
    Ok(reply)
}

/// Curation turns an approved record back into a draft when its wording
/// changes. One command must not do that, so it is refused here.
fn keeps_approvals(clone: &Path, base: &store::Snapshot) -> Result<(), Refusal> {
    let after = store::load(clone).map_err(|_| ("unavailable", "The candidate cannot be read."))?;
    let approved = |entry: &store::Entry| {
        entry
            .resource
            .as_ref()
            .is_some_and(|resource| resource.authoritative())
    };
    let kept = base.entries.iter().all(|(id, old)| {
        !approved(old)
            || after.entries.get(id).is_some_and(|new| {
                approved(new) && store::wording(old).ok() == store::wording(new).ok()
            })
    }) && after
        .entries
        .iter()
        .all(|(id, new)| !approved(new) || base.entries.get(id).is_some_and(approved));
    kept.then_some(()).ok_or((
        "blocked",
        "The selection changes the wording of an approved record. Restore it; only the owner's review can replace approved wording.",
    ))
}

pub(super) fn reply(mut curated: Value, head: &str, digest: &str, applied: bool) -> Value {
    let result = &mut curated["result"];
    result["commit"] = json!(head);
    result["digest"] = json!(digest);
    result["preview"] = json!(!applied);
    let candidate = result
        .as_object_mut()
        .and_then(|map| map.remove("candidate_revision"));
    // Once applied, the catalogue here is at the candidate.
    if applied && let Some(candidate) = candidate {
        curated["revision"] = candidate;
    }
    curated
}
