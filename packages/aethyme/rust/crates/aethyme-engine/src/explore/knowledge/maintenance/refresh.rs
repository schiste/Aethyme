//! Produce a replayable selection for bounded public excerpt refreshes.
//! Never import text from the working tree or grant publication authority.
use super::*;
use aethyme_graph_schema::knowledge::{
    Kind, Relation,
    profiles::{Actor, Authority, Editorial},
};

pub(super) fn selections(snapshot: &Snapshot, c: &Catalog, review: &Value) -> Vec<Value> {
    let visible = c
        .facts
        .iter()
        .filter(|f| !f.item.historical)
        .map(|f| f.item.id.as_str())
        .collect::<BTreeSet<_>>();
    let mut groups = BTreeMap::<&str, BTreeSet<&str>>::new();
    for row in review["packet"].as_array().into_iter().flatten() {
        if row["direct"] != true || row["action"] != "propose_update" {
            continue;
        }
        let Some(id) = row["id"].as_str() else {
            continue;
        };
        if let Some(domain) = snapshot
            .entries
            .get(id)
            .and_then(|e| e.node.home.as_deref())
            && let Some(root) = ancestry(snapshot, domain, &mut BTreeMap::new())
        {
            groups.entry(root).or_default().insert(id);
        }
    }
    let mut budget = 24 * 1024usize;
    groups
        .into_iter()
        .filter_map(|(domain, ids)| {
            let choice = collect(snapshot, domain, ids, &visible)?;
            budget = budget.checked_sub(choice.to_string().len())?;
            Some(choice)
        })
        .collect()
}

fn collect<'a>(
    snapshot: &'a Snapshot,
    domain: &str,
    ids: BTreeSet<&'a str>,
    visible: &BTreeSet<&str>,
) -> Option<Value> {
    let mut children = BTreeMap::new();
    let mut todo = ids;
    let mut records = BTreeMap::new();
    let mut seen = BTreeSet::new();
    while let Some(id) = todo.pop_first() {
        if !seen.insert(id) {
            continue;
        }
        if !visible.contains(id) || records.len() >= 64 {
            return None;
        }
        let item = snapshot.entries.get(id)?;
        let r = item.resource.as_ref()?;
        let source = item.node.source.as_ref()?;
        let home = item.node.home.as_deref()?;
        if !matches!(
            item.node.kind,
            Kind::Document
                | Kind::Concept
                | Kind::Requirement
                | Kind::Decision
                | Kind::Component
                | Kind::Capability
        ) || ancestry(snapshot, home, &mut children)? != domain
            || item.node.partial
            || item.terms.is_some()
            || item.links.len() > 12
            || r.provenance.actor != Actor::Automation
            || r.provenance.rationale != "Selected public document excerpt"
            || !matches!(
                (r.lifecycle.editorial, r.lifecycle.authority),
                (Editorial::Draft, Authority::Advisory)
                    | (Editorial::Approved, Authority::Normative)
            )
            || !r.profiles.is_empty()
            || !r.evidence.is_empty()
            || r.editions.len() != 1
        {
            return None;
        }
        let edition = r.editions.first()?;
        let mut refs = BTreeSet::new();
        let mut implements = BTreeSet::new();
        for edge in &item.links {
            if !matches!(edge.relation, Relation::References | Relation::Implements)
                || edge.qualifier.is_some()
                || !visible.contains(edge.to.as_str())
            {
                return None;
            }
            todo.insert(edge.to.as_str());
            let links = if edge.relation == Relation::Implements {
                &mut implements
            } else {
                &mut refs
            };
            links.insert(edge.to.split('_').nth(1)?);
        }
        let slug = id.split('_').nth(1)?;
        let mut row = json!({"id":id,"slug":slug,"path":source.path,"first":source.start_line,"last":source.end_line,"references":refs,
             "title":edition.title,"language":edition.language});
        if !implements.is_empty() {
            row["implements"] = json!(implements);
        }
        if item.node.kind != Kind::Document {
            row["kind"] = json!(item.node.kind);
        }
        if home != domain {
            row["home"] = json!(home.split('_').nth(1)?);
        }
        if records.insert(slug, row).is_some() {
            return None;
        }
    }
    Some(
        json!({"domain_id":domain,"domain":domain.split('_').nth(1)?,"subdomains":children.into_values().collect::<Vec<_>>(),"documents":records.into_values().collect::<Vec<_>>()}),
    )
}

fn ancestry<'a>(
    snapshot: &'a Snapshot,
    mut id: &'a str,
    children: &mut BTreeMap<&'a str, Value>,
) -> Option<&'a str> {
    for _ in 0..=16 {
        let d = snapshot.entries.get(id)?.governance.as_ref()?;
        if d.policy.visibility != Visibility::Public || !d.policy.denied.is_empty() {
            return None;
        }
        let Some(parent) = d.parent.as_deref() else {
            return Some(id);
        };
        let slug = id.split('_').nth(1)?;
        let item = json!({"slug":slug,"id":id,"parent":parent.split('_').nth(1)?});
        if children
            .insert(slug, item.clone())
            .is_some_and(|prev| prev != item)
            || children.len() > 16
        {
            return None;
        }
        id = parent;
    }
    None
}
