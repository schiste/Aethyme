//! Advisory change review. Publication remains the responsibility of K5.
use super::*;
mod refresh;
use aethyme_graph_schema::knowledge::Visibility;

/// Return public, deduplicated remediation keyed to the changed source or
/// its directly related record. A declaration of no impact is never approval.
pub fn review(
    root: &Path,
    changed: &[String],
    reason: Option<&str>,
) -> Result<Value, &'static str> {
    run_review(root, changed, reason, false)
}

/// Only the broker can compare committed passages in a trusted checkout.
/// The request API remains path-only and never starts Git for this comparison.
pub fn review_checkout(root: &Path, changed: &[String]) -> Result<Value, &'static str> {
    run_review(root, changed, None, true)
}

fn run_review(
    root: &Path,
    changed: &[String],
    reason: Option<&str>,
    compare: bool,
) -> Result<Value, &'static str> {
    if !crate::knowledge_service::switch::on("AETHYME_KNOWLEDGE_K6", root)
        || !crate::knowledge_service::switch::on("AETHYME_KNOWLEDGE_K4", root)
    {
        return Err("unavailable");
    }
    let _span = span("knowledge_obligations");
    let snapshot = store::load(root).map_err(|_| "unavailable")?;
    let catalog = project::scoped(&snapshot, Visibility::Public);
    let mut unchanged = BTreeSet::new();
    let mut checked = 0;
    let mut uncertain = 0;
    if compare {
        let paths = changed.iter().collect::<BTreeSet<_>>();
        let mut reader = crate::knowledge_service::curate::passages::Reader::new(root);
        for f in &catalog.facts {
            if f.item.historical || !paths.contains(&f.item.path) {
                continue;
            }
            match snapshot
                .entries
                .get(&f.item.id)
                .filter(|entry| {
                    entry.resource.as_ref().is_some_and(|r| {
                        r.lifecycle.editorial
                            == aethyme_graph_schema::knowledge::profiles::Editorial::Draft
                    })
                })
                .and_then(|entry| reader.matches(entry))
            {
                Some(same) => {
                    checked += 1;
                    if same {
                        unchanged.insert(f.item.id.clone());
                    }
                }
                None => uncertain += 1,
            }
        }
    }
    let mut result = assess(&catalog, changed, reason, &snapshot.revision, &unchanged);
    if compare {
        result["passages"] =
            json!({"checked":checked,"unchanged":unchanged.len(),"unknown":uncertain});
    }
    result["refresh_previews"] = json!(refresh::selections(&snapshot, &catalog, &result));
    Ok(result)
}

fn assess(
    c: &Catalog,
    changed: &[String],
    reason: Option<&str>,
    revision: &str,
    unchanged: &BTreeSet<String>,
) -> Value {
    let paths: BTreeSet<_> = changed.iter().map(String::as_str).collect();
    let direct: BTreeSet<_> = c
        .facts
        .iter()
        .filter(|f| {
            !f.item.historical
                && paths.contains(f.item.path.as_str())
                && !unchanged.contains(&f.item.id)
        })
        .map(|f| f.item.id.as_str())
        .collect();
    let mut actions = BTreeMap::new();
    for f in &c.facts {
        let i = &f.item;
        if i.historical
            || !(direct.contains(i.id.as_str())
                || i.references.iter().any(|id| direct.contains(id.as_str())))
        {
            continue;
        }
        let action = if f.authoritative {
            "human_review"
        } else if i.fields.contains_key("gap") {
            "record_discrepancy"
        } else {
            "propose_update"
        };
        actions.insert(i.id.clone(), action);
    }
    let justified = reason.is_some_and(|s| s.trim().len() >= 12 && s.len() <= 500);
    let mapped = c
        .facts
        .iter()
        .filter(|f| !f.item.historical)
        .map(|f| f.item.path.as_str())
        .collect::<BTreeSet<_>>();
    let implementation = paths
        .iter()
        .any(|p| !p.starts_with(".aethyme/knowledge/") && !mapped.contains(*p));
    let unclassified = implementation && (!actions.is_empty() || !justified);
    let omitted = actions.len().saturating_sub(16);
    let review = actions.iter().take(16).collect::<BTreeMap<_, _>>();
    let packet=review.iter().map(|(id,action)|json!({
        "id":id,"action":action,"direct":direct.contains(id.as_str()),
        "read_request":{"schema_version":1,"operation":"review","request":id,"revision":revision},
        "impact_request":{"schema_version":1,"operation":"impact","request":id,"revision":revision},
        "draft_update":if **action=="propose_update"{Some(json!({"subject":id,"base_revision":revision,"status":"draft","required":["change","rationale","source_revision","evidence"]}))}else{None}
    })).collect::<Vec<_>>();
    let count = actions.len() + usize::from(unclassified);
    let noop = justified && actions.is_empty();
    json!({"schema_version":1,"revision":revision,"changed":paths.len(),"pending":count,"unclassified":unclassified,
        "review":review,"packet":packet,"omitted":omitted,"justified_noop":noop,
        "check":["documentation","acceptance_evidence","terminology","decision","durable_lesson"],"publication_authorized":false})
}

#[cfg(test)]
mod tests;
