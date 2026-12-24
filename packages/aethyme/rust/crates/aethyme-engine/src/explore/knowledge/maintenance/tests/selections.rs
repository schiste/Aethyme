//! A refresh preview is offered only for records publish could have written.
use super::super::refresh::selections;
use super::super::*;
use crate::knowledge_service::test_support::{domain, record, snapshot};
use aethyme_graph_schema::knowledge::{
    Edge, Kind, Relation, Visibility,
    profiles::{Actor, Editorial},
};

fn link(entry: &mut store::Entry, to: &str, relation: Relation) {
    let from = entry.node.id.clone();
    entry.links.insert(Edge {
        from,
        to: to.into(),
        relation,
        qualifier: None,
    });
}

/// A component in a subdomain implementing a requirement in its domain.
fn good() -> Snapshot {
    let mut part = record("component_part_1", "Part", "body");
    part.node.kind = Kind::Component;
    part.node.home = Some("domain_sub_1".into());
    link(&mut part, "requirement_need_1", Relation::Implements);
    link(&mut part, "document_note_1", Relation::References);
    let mut need = record("requirement_need_1", "Need", "body");
    need.node.home = Some("domain_top_1".into());
    let mut note = record("document_note_1", "Note", "body");
    note.node.kind = Kind::Document;
    note.node.home = Some("domain_top_1".into());
    let mut snapshot = snapshot(vec![part, need, note]);
    snapshot
        .entries
        .insert("domain_top_1".into(), domain("domain_top_1"));
    let mut sub = domain("domain_sub_1");
    sub.governance.as_mut().unwrap().parent = Some("domain_top_1".into());
    snapshot.entries.insert("domain_sub_1".into(), sub);
    snapshot
}

fn previews(snapshot: &Snapshot) -> Vec<Value> {
    let catalog = project::visible(snapshot);
    let review = json!({"packet":[
        {"id":"component_part_1","direct":true,"action":"propose_update"},
        {"id":"requirement_need_1","direct":false,"action":"propose_update"},
        {"direct":true,"action":"propose_update"}]});
    selections(snapshot, &catalog, &review)
}

#[test]
fn a_preview_carries_links_kinds_and_the_domain_chain() {
    let shown = previews(&good());
    assert_eq!(shown.len(), 1, "{shown:?}");
    let choice = &shown[0];
    assert_eq!(choice["domain"], "top");
    assert_eq!(choice["domain_id"], "domain_top_1");
    assert_eq!(
        choice["subdomains"],
        json!([{"slug":"sub","id":"domain_sub_1","parent":"top"}])
    );
    let documents = choice["documents"].as_array().unwrap();
    assert_eq!(documents.len(), 3);
    let part = documents.iter().find(|d| d["slug"] == "part").unwrap();
    assert_eq!(part["home"], "sub");
    assert_eq!(part["kind"], "component");
    assert_eq!(part["implements"], json!(["need"]));
    assert_eq!(part["references"], json!(["note"]));
    assert_eq!((&part["first"], &part["last"]), (&json!(1), &json!(1)));
    let note = documents.iter().find(|d| d["slug"] == "note").unwrap();
    assert!(note.get("kind").is_none() && note.get("home").is_none());
}

#[test]
fn any_record_publish_could_not_write_withholds_the_preview() {
    type Break = fn(&mut Snapshot);
    fn part(snapshot: &mut Snapshot) -> &mut store::Entry {
        snapshot.entries.get_mut("component_part_1").unwrap()
    }
    fn resource(
        snapshot: &mut Snapshot,
    ) -> &mut aethyme_graph_schema::knowledge::profiles::Resource {
        part(snapshot).resource.as_mut().unwrap()
    }
    let cases: [(&str, Break); 12] = [
        ("partial", |s| part(s).node.partial = true),
        ("no source", |s| part(s).node.source = None),
        ("other kind", |s| part(s).node.kind = Kind::Test),
        ("written by hand", |s| {
            resource(s).provenance.actor = Actor::Agent
        }),
        ("other rationale", |s| {
            resource(s).provenance.rationale = "mine".into()
        }),
        ("in review", |s| {
            resource(s).lifecycle.editorial = Editorial::InReview
        }),
        ("two editions", |s| {
            let extra = resource(s).editions[0].clone();
            resource(s).editions.push(extra);
        }),
        ("other relation", |s| {
            link(part(s), "document_note_1", Relation::Related)
        }),
        ("hidden link", |s| {
            s.entries.get_mut("document_note_1").unwrap().node.home = None;
        }),
        ("same slug", |s| {
            let mut twin = s.entries["document_note_1"].clone();
            twin.node.id = "document_need_2".into();
            s.entries.insert("document_need_2".into(), twin);
            link(part(s), "document_need_2", Relation::References);
        }),
        ("private parent", |s| {
            let top = s.entries.get_mut("domain_top_1").unwrap();
            top.governance.as_mut().unwrap().policy.visibility = Visibility::Private;
        }),
        ("domain cycle", |s| {
            let top = s.entries.get_mut("domain_top_1").unwrap();
            top.governance.as_mut().unwrap().parent = Some("domain_sub_1".into());
        }),
    ];
    for (case, broken) in cases {
        let mut snapshot = good();
        broken(&mut snapshot);
        assert!(previews(&snapshot).is_empty(), "{case}");
    }
}
