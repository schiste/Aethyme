use super::*;

pub(super) fn assess(c: &Catalog, scope: &str, limit: usize) -> Value {
    let _span = span("knowledge_drift");
    let mut issues = BTreeSet::new();
    let mut rows = Vec::new();
    let mut historical = 0;
    let mut inventory = BTreeMap::new();
    let mut historical_terms = BTreeMap::new();
    for f in &c.facts {
        if f.authoritative {
            for key in f.item.fields.keys() {
                if let Some(term) = key.strip_prefix("historic:") {
                    historical_terms.insert(term, f);
                }
            }
        }
        if !f.item.historical && f.item.kind == "inventory" {
            inventory.insert(&f.item.id, f);
        }
    }
    let mut bytes = 0;
    for f in &c.facts {
        let i = &f.item;
        if i.historical {
            historical += 1;
            continue;
        }
        if scope != "*" && i.path != scope && !i.references.contains(scope) && i.id != scope {
            continue;
        }
        let key = if i.id.is_empty() {
            format!("{}:{}", i.path, i.start)
        } else {
            i.id.clone()
        };
        let mut add = |reason: &'static str, other: Option<&Fact>| {
            if !issues.insert((key.clone(), reason)) || rows.len() >= limit {
                return;
            }
            let report = json!({"reason":reason,"source":rank::citation(f),"comparison":other.map(rank::citation),"action":"human_review"});
            let size = report.to_string().len();
            if bytes + size <= 8192 {
                bytes += size;
                rows.push(report);
            }
        };
        if i.fields.contains_key("unlocated") {
            add("source_unknown", None);
        }
        if f.origin == "native" {
            for token in i.text.split_whitespace() {
                if let Some(target) = historical_terms.get(token) {
                    add("historical_term", Some(target));
                }
            }
        }
        if let Some(gap) = i.fields.get("gap") {
            add(
                if gap == "unsupported_release" {
                    "unsupported_release"
                } else {
                    "missing_implementation"
                },
                None,
            );
        }
        if i.kind == "inventory" {
            if i.owner.is_none() {
                add("ownership_unknown", None);
            }
            let status = i.fields.get("status").map(String::as_str);
            if status == Some("missing") {
                add("missing_implementation", None);
            }
            if let Some(other) = inventory.get(&i.id)
                && i.fields.get("status") != other.item.fields.get("status")
            {
                add("disputed_status", Some(other));
            }
        }
        if i.kind == "help" || i.path.to_ascii_lowercase().contains("help") {
            for token in i.text.split(|c: char| !c.is_alphanumeric() && c != '-') {
                if let Some(other) = inventory.get(&token.to_owned())
                    && other
                        .item
                        .fields
                        .get("status")
                        .is_some_and(|s| matches!(s.as_str(), "missing" | "dropped"))
                {
                    add("check_help_matrix", Some(other));
                }
            }
        }
    }
    json!({"findings":rows,"omitted":issues.len()-rows.len(),"historical_excluded":historical,"edits":0,"comparison_bytes":bytes})
}
