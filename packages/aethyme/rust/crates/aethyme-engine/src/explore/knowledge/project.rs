use super::*;
use aethyme_graph_schema::knowledge::{
    Relation, Visibility, domains,
    profiles::{Applicability, Editorial, Implementation},
};

pub(super) fn visible(snapshot: &Snapshot) -> Catalog {
    scoped(snapshot, Visibility::Public)
}
pub(super) fn scoped(snapshot: &Snapshot, clearance: Visibility) -> Catalog {
    let _span = span("knowledge_visibility");
    let mut catalog = Catalog::default();
    let domains = snapshot
        .entries
        .iter()
        .filter_map(|(id, e)| Some((id.clone(), e.governance.clone()?)))
        .collect();
    let mut permitted = BTreeSet::new();
    for (id, entry) in &snapshot.entries {
        if let Some(source) = &entry.node.source {
            catalog.excluded.insert(source.path.clone());
        }
        let Some(resource) = &entry.resource else {
            continue;
        };
        catalog.excluded.insert(resource.provenance.source.clone());
        let Some(home) = &entry.node.home else {
            continue;
        };
        let Ok((policy, _)) = domains::resolve(&domains, home) else {
            continue;
        };
        if policy.denied.is_empty() && resource.visible(policy.visibility, clearance) {
            permitted.insert(id.clone());
        }
    }
    let superseded: BTreeSet<_> = permitted
        .iter()
        .flat_map(|id| snapshot.entries[id].links.iter())
        .filter(|e| e.relation == Relation::Supersedes)
        .map(|e| &e.to)
        .collect();
    for id in &permitted {
        let entry = &snapshot.entries[id];
        let Some(resource) = &entry.resource else {
            continue;
        };
        let aliases = entry
            .terms
            .iter()
            .flat_map(|t| {
                t.aliases
                    .iter()
                    .chain(&t.historical)
                    .chain(t.preferred.values())
                    .chain(&t.external)
            })
            .cloned()
            .collect::<BTreeSet<_>>();
        let historical = superseded.contains(id)
            || resource.lifecycle.applicability == Applicability::Historical
            || resource.lifecycle.editorial == Editorial::Withdrawn;
        let current = resource.lifecycle.applicability == Applicability::Current
            && resource.authoritative()
            && !entry.node.partial
            && !historical;
        let mut fields = BTreeMap::new();
        if let Some(home) = &entry.node.home {
            fields.insert("domain".into(), home.clone());
        }
        fields.insert(
            "audience".into(),
            format!("{:?}", resource.lifecycle.visibility).to_lowercase(),
        );
        for edge in entry.links.iter().filter(|e| permitted.contains(&e.to)) {
            let relation = serde_json::to_value(edge.relation).expect("serializable relation");
            fields.insert(
                format!("edge:{}", edge.to),
                relation.as_str().unwrap_or("references").to_owned(),
            );
        }
        if let Some(alternative) = resource.provenance.rejected_alternatives.first() {
            fields.insert("rejected".into(), alternative.chars().take(120).collect());
        }
        fields.insert(
            "editorial".into(),
            serde_json::to_value(resource.lifecycle.editorial)
                .unwrap_or_default()
                .as_str()
                .unwrap_or("unknown")
                .to_owned(),
        );
        fields.insert("kind".into(), format!("{:?}", entry.node.kind));
        if let Some(terms) = &entry.terms {
            for old in &terms.historical {
                fields.insert(format!("historic:{old}"), id.clone());
            }
        }
        if let Some(s) = &entry.node.source {
            fields.insert("source_revision".into(), s.revision.clone());
        }
        if entry.node.source.is_none() {
            fields.insert("unlocated".into(), String::new());
        }
        if resource.lifecycle.implementation == Implementation::Unimplemented {
            fields.insert("gap".into(), "missing_implementation".into());
        }
        if resource.lifecycle.implementation == Implementation::Shipped
            && !resource.evidence.iter().any(|e| {
                e.visibility == Visibility::Public
                    && e.resource_revision == resource.revision
                    && e.passed
            })
        {
            fields.insert("gap".into(), "unsupported_release".into());
        }
        let source = entry.node.source.as_ref();
        for edition in &resource.editions {
            let item = Item {
                kind: "resource",
                id: id.clone(),
                title: edition.title.clone(),
                path: source.map_or_else(|| resource.provenance.source.clone(), |s| s.path.clone()),
                anchor: edition.edition.clone(),
                start: source.map_or(1, |s| s.start_line),
                end: source.map_or(1, |s| s.end_line),
                historical,
                owner: None,
                text: edition.body.clone(),
                references: entry
                    .links
                    .iter()
                    .filter(|e| permitted.contains(&e.to))
                    .map(|e| e.to.clone())
                    .collect(),
                fields: fields.clone(),
            };
            catalog.facts.push(Fact {
                item,
                revision: resource.revision.clone(),
                language: edition.language.clone(),
                origin: "declared",
                state: if historical {
                    "archived"
                } else if current {
                    "current"
                } else {
                    "unknown"
                },
                authoritative: current && source.is_some(),
                aliases: aliases.clone(),
            });
        }
    }
    catalog
}

pub(super) fn diagnostics(c: &Catalog) -> Value {
    let mut known = BTreeSet::new();
    let mut duplicates = 0;
    let mut classes = BTreeMap::new();
    for f in &c.facts {
        let i = &f.item;
        *classes.entry(i.kind).or_insert(0usize) += 1;
        known.insert(i.path.clone());
        if !i.id.is_empty() && !known.insert(i.id.clone()) {
            duplicates += 1;
        }
        if !i.anchor.is_empty() {
            known.insert(format!("{}#{}", i.path, i.anchor));
        }
    }
    let mut unknown = 0;
    let mut total = 0;
    for f in &c.facts {
        for r in &f.item.references {
            total += 1;
            let resolved = if r.starts_with('#') {
                known.contains(&format!("{}{r}", f.item.path))
            } else {
                known.contains(r)
            };
            if !resolved {
                unknown += 1;
            }
        }
    }
    json!({"by_kind":classes,"duplicates":duplicates,"references":total,"unresolved":unknown,"history_limit":32,"history_complete":null})
}

pub(crate) fn public_ids(snapshot: &Snapshot) -> BTreeSet<String> {
    visible(snapshot)
        .facts
        .into_iter()
        .filter(|f| !f.item.historical)
        .map(|f| f.item.id)
        .collect()
}
