use super::*;
use aethyme_graph_schema::knowledge::{
    Edge, Kind, Layer, Node, SourceRange,
    domains::{Domain, Policy, Terms},
    profiles::{
        Actor, Applicability, Authority, Edition, Editorial, Implementation, Lifecycle, Provenance,
        Resource,
    },
};

fn entry(id: &str, path: &str) -> Entry {
    let domain = id == "root";
    Entry {
        node: Node {
            id: id.into(),
            kind: if domain { Kind::Domain } else { Kind::Document },
            layer: Layer::Intent,
            home: (!domain).then(|| "root".into()),
            profile: None,
            partial: false,
            source: Some(SourceRange {
                path: path.into(),
                revision: "one".into(),
                start_line: 1,
                end_line: 1,
            }),
        },
        governance: domain.then(|| Domain {
            parent: None,
            policy: Policy {
                visibility: Visibility::Public,
                denied: Default::default(),
            },
        }),
        resource: None,
        terms: None,
        links: Default::default(),
    }
}

pub(super) fn base() -> (Key, Snapshot) {
    let mut snap = Snapshot::default();
    snap.revision = "one".into();
    snap.entries.insert("root".into(), entry("root", "domain"));
    snap.entries.insert("doc".into(), entry("doc", "old"));
    (
        Key {
            repository: "repo".into(),
            committed_revision: "one".into(),
            clearance: Visibility::Public,
            policy_revision: "p".into(),
            analyzer: "a".into(),
            schema: aethyme_graph_schema::knowledge::VERSION,
        },
        snap,
    )
}

#[test]
fn knowledge_view_masks_renames_and_deletions_without_affecting_other_readers() {
    let (key, mut snap) = base();
    let cancel = AtomicBool::new(false);
    let (generation, _) = Generation::build(key.clone(), &snap, &cancel).unwrap();
    let mut a = generation.session(&key, "a").unwrap();
    let b = generation.session(&key, "b").unwrap();
    let staged = Changes::from([("doc".into(), Some(entry("doc", "new")))]);
    let old = Posting::Path("old".into());
    let new = Posting::Path("new".into());
    let cost = a
        .refresh(&key, "a", &staged, &Changes::new(), &cancel)
        .unwrap();
    assert_eq!(cost.examined, 1);
    assert_eq!(b.lookup(&key, "b", &old, 10).unwrap(), ["doc"]);
    assert!(a.lookup(&key, "a", &old, 10).unwrap().is_empty());
    assert_eq!(a.lookup(&key, "a", &new, 10).unwrap(), ["doc"]);
    assert_eq!(a.lookup(&key, "b", &new, 10), Err(Error::Identity));
    let working = Changes::from([("doc".into(), None)]);
    a.refresh(&key, "a", &staged, &working, &cancel).unwrap();
    snap.entries.remove("doc");
    let (clean, _) = Generation::build(key.clone(), &snap, &cancel).unwrap();
    let fresh = clean.session(&key, "a").unwrap();
    for q in [new, old, Posting::Domain("root".into())] {
        assert_eq!(a.lookup(&key, "a", &q, 10), fresh.lookup(&key, "a", &q, 10));
    }
}

#[test]
fn knowledge_view_requires_fresh_policy_and_never_partially_installs_a_cancelled_delta() {
    let (key, mut snap) = base();
    let cancel = AtomicBool::new(false);
    let (generation, _) = Generation::build(key.clone(), &snap, &cancel).unwrap();
    let mut view = generation.session(&key, "a").unwrap();
    let mut private = key.clone();
    private.clearance = Visibility::Private;
    assert!(matches!(
        generation.session(&private, "a"),
        Err(Error::Identity)
    ));
    let change = Changes::from([("root".into(), None)]);
    assert_eq!(
        view.refresh(&key, "a", &change, &Changes::new(), &cancel)
            .unwrap_err(),
        Error::RebuildRequired
    );
    cancel.store(true, Ordering::Relaxed);
    assert_eq!(
        view.refresh(&key, "a", &Changes::new(), &Changes::new(), &cancel)
            .unwrap_err(),
        Error::Cancelled
    );
    let old = Posting::Path("old".into());
    assert_eq!(view.lookup(&key, "a", &old, 1).unwrap(), ["doc"]);
    cancel.store(false, Ordering::Relaxed);
    snap.entries
        .get_mut("root")
        .unwrap()
        .governance
        .as_mut()
        .unwrap()
        .policy
        .visibility = Visibility::Private;
    let (private_base, _) = Generation::build(key.clone(), &snap, &cancel).unwrap();
    assert!(
        private_base
            .session(&key, "a")
            .unwrap()
            .lookup(&key, "a", &old, 1)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn every_posting_family_is_indexed_and_a_hidden_target_answers_nothing() {
    let (key, mut snap) = base();
    let cancel = AtomicBool::new(false);
    let doc = snap.entries.get_mut("doc").unwrap();
    doc.links.insert(Edge {
        from: "doc".into(),
        to: "root".into(),
        relation: Relation::References,
        qualifier: None,
    });
    doc.terms = Some(Terms {
        preferred: BTreeMap::from([("en".into(), "Guide".into())]),
        aliases: BTreeSet::from(["Manual".into()]),
        historical: BTreeSet::from(["Primer".into()]),
        external: BTreeSet::new(),
    });
    doc.resource = Some(record("doc", "Export Guide", "writes CSV"));
    let (generation, cost) = Generation::build(key.clone(), &snap, &cancel).unwrap();
    assert!(cost.postings > 8);
    let view = generation.session(&key, "a").unwrap();
    let find = |posting| view.lookup(&key, "a", &posting, 10).unwrap();
    for word in ["export", "guide", "writes", "csv"] {
        assert_eq!(find(Posting::Term(word.into())), ["doc"], "{word}");
    }
    for label in ["guide", "manual", "primer"] {
        assert_eq!(find(Posting::Alias(label.into())), ["doc"], "{label}");
    }
    let incoming = Posting::Incoming(Relation::References, "root".into());
    assert_eq!(find(incoming.clone()), ["doc"]);
    let hidden = Posting::Incoming(Relation::References, "absent".into());
    assert!(find(hidden).is_empty());
    assert!(view.lookup(&key, "a", &incoming, 0).unwrap().is_empty());
}

#[test]
fn a_limited_lookup_returns_the_smallest_ids_across_layers() {
    let (key, snap) = base();
    let cancel = AtomicBool::new(false);
    let (generation, _) = Generation::build(key.clone(), &snap, &cancel).unwrap();
    let mut view = generation.session(&key, "a").unwrap();
    let added = |ids: &[&str]| {
        ids.iter()
            .map(|id| (id.to_string(), Some(entry(id, "old"))))
            .collect::<Changes>()
    };
    // The working layer is read first, so later layers must displace its ids.
    view.refresh(&key, "a", &added(&["b", "y"]), &added(&["m", "z"]), &cancel)
        .unwrap();
    let old = Posting::Path("old".into());
    assert_eq!(view.lookup(&key, "a", &old, 2).unwrap(), ["b", "doc"]);
    assert_eq!(view.lookup(&key, "a", &old, 1).unwrap(), ["b"]);
}

#[test]
fn a_generation_refuses_a_wrong_identity_or_an_unplaceable_record() {
    let (key, snap) = base();
    let cancel = AtomicBool::new(false);
    let build = |key: Key, snap: &Snapshot| {
        Generation::build(key, snap, &cancel).map(|(_, cost)| cost.examined)
    };
    let mut wrong = key.clone();
    wrong.analyzer = " ".into();
    assert_eq!(build(wrong, &snap), Err(Error::Identity));
    let mut moved = snap.clone();
    moved.entries.insert("alias".into(), entry("doc", "p"));
    assert_eq!(build(key.clone(), &moved), Err(Error::Identity));
    let mut homeless = snap.clone();
    homeless.entries.get_mut("doc").unwrap().node.home = None;
    assert_eq!(build(key.clone(), &homeless), Err(Error::UnresolvedPolicy));
    cancel.store(true, Ordering::Relaxed);
    assert_eq!(build(key.clone(), &snap), Err(Error::Cancelled));
    cancel.store(false, Ordering::Relaxed);
    let (generation, _) = Generation::build(key.clone(), &snap, &cancel).unwrap();
    let mut view = generation.session(&key, "a").unwrap();
    let none = Changes::new();
    assert_eq!(
        view.refresh(&key, "b", &none, &none, &cancel).unwrap_err(),
        Error::Identity
    );
}

fn record(id: &str, title: &str, body: &str) -> Resource {
    Resource {
        id: id.into(),
        revision: "one".into(),
        profiles: vec![],
        lifecycle: Lifecycle {
            visibility: Visibility::Public,
            editorial: Editorial::Draft,
            authority: Authority::Advisory,
            implementation: Implementation::NotApplicable,
            applicability: Applicability::Current,
        },
        provenance: Provenance {
            source: "a.md".into(),
            source_revision: "abc".into(),
            actor: Actor::Human,
            rationale: "why".into(),
            rejected_alternatives: vec![],
        },
        evidence: vec![],
        editions: vec![Edition {
            language: "en".into(),
            edition: "1".into(),
            title: title.into(),
            body: body.into(),
        }],
    }
}

#[test]
fn a_shadowed_target_answers_from_its_delta_and_a_cancelled_refresh_changes_nothing() {
    let (key, snap) = base();
    let cancel = AtomicBool::new(false);
    let (generation, _) = Generation::build(key.clone(), &snap, &cancel).unwrap();
    let mut view = generation.session(&key, "a").unwrap();
    let mut changed = entry("target", "old");
    changed.links.insert(Edge {
        from: "target".into(),
        to: "doc".into(),
        relation: Relation::References,
        qualifier: None,
    });
    let changes = Changes::from([("target".to_string(), Some(changed))]);
    view.refresh(&key, "a", &changes, &Changes::new(), &cancel)
        .unwrap();
    let incoming = Posting::Incoming(Relation::References, "target".into());
    assert!(view.lookup(&key, "a", &incoming, 10).unwrap().is_empty());
    cancel.store(true, Ordering::Relaxed);
    assert_eq!(
        view.refresh(&key, "a", &changes, &Changes::new(), &cancel)
            .unwrap_err(),
        Error::Cancelled
    );
    let old = Posting::Path("old".into());
    assert_eq!(view.lookup(&key, "a", &old, 10).unwrap(), ["doc", "target"]);
}
