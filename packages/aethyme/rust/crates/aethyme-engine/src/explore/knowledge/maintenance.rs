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
    if std::env::var("AETHYME_KNOWLEDGE_K6").as_deref() != Ok("1")
        || std::env::var("AETHYME_KNOWLEDGE_K4").as_deref() != Ok("1")
    {
        return Err("unavailable");
    }
    let _span = span("knowledge_obligations");
    let snapshot = store::load(root).map_err(|_| "unavailable")?;
    let catalog = project::scoped(&snapshot, Visibility::Public);
    let mut result = assess(&catalog, changed, reason, &snapshot.revision);
    result["refresh_previews"] = json!(refresh::selections(&snapshot, &catalog, &result));
    Ok(result)
}

fn assess(c: &Catalog, changed: &[String], reason: Option<&str>, revision: &str) -> Value {
    let paths: BTreeSet<_> = changed.iter().map(String::as_str).collect();
    let direct: BTreeSet<_> = c
        .facts
        .iter()
        .filter(|f| paths.contains(f.item.path.as_str()))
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
#[test]
fn no_implicit_clearance() {
    let mut c = Catalog::default();
    let path = vec!["src/api.rs".to_string()];
    assert_eq!(assess(&c, &path, None, "r")["pending"], 1);
    assert_eq!(
        assess(&c, &path, Some("mechanical rename only"), "r")["justified_noop"],
        true
    );
    let mut item = aethyme_producers::native::discover("src/api.rs", "// contract")
        .pop()
        .unwrap();
    item.id = "feature".into();
    c.facts.push(Fact {
        item,
        revision: "r".into(),
        language: "en".into(),
        origin: "declared",
        state: "current",
        authoritative: true,
        aliases: BTreeSet::new(),
    });
    let report = assess(&c, &path, Some("mechanical rename only"), "r");
    assert_eq!(report["review"]["feature"], "human_review");
    assert_eq!(report["justified_noop"], false);
    assert!(report["packet"][0]["draft_update"].is_null());
    c.facts[0].authoritative = false;
    let report = assess(
        &c,
        &["src/api.rs".to_owned(), "guide.md".to_owned()],
        None,
        "new",
    );
    assert_eq!(report["unclassified"], true);
    assert_eq!(report["pending"], 2);
    assert_eq!(report["packet"][0]["draft_update"]["base_revision"], "new");
    assert_eq!(report["packet"][0]["impact_request"]["request"], "feature");
    assert_eq!(report["publication_authorized"], false);
}
