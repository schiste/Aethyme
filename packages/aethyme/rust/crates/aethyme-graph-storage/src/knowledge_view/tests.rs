use super::*;
use aethyme_graph_schema::knowledge::{
    Kind, Layer, Node, SourceRange,
    domains::{Domain, Policy},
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
