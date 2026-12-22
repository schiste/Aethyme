use super::*;
use aethyme_graph_schema::knowledge::{SourceRange, Visibility, domains::Policy};

const A: &str = "domain_a_0123456789";
const B: &str = "domain_b_0123456789";
const C: &str = "domain_c_0123456789";

fn fixture() -> Snapshot {
    let mut snapshot = Snapshot::default();
    for id in [A, B, C] {
        snapshot.entries.insert(
            id.into(),
            Entry {
                node: Node {
                    id: id.into(),
                    kind: Kind::Domain,
                    layer: Layer::Intent,
                    home: None,
                    source: None,
                    partial: false,
                    profile: None,
                },
                resource: None,
                terms: None,
                governance: Some(Domain {
                    parent: None,
                    policy: Policy {
                        visibility: Visibility::Public,
                        denied: BTreeSet::new(),
                    },
                }),
                links: BTreeSet::new(),
            },
        );
    }
    snapshot
}

#[test]
fn field_conflict_retains_unrelated_changes() {
    let base = fixture();
    let mut left = fixture();
    let mut right = fixture();
    let source = |file: &str| SourceRange {
        path: file.into(),
        revision: "one".into(),
        start_line: 1,
        end_line: 2,
    };
    left.entries.get_mut(A).unwrap().node.source = Some(source("one"));
    right.entries.get_mut(A).unwrap().node.partial = true;
    let clean = compare(&base, &left, &right).unwrap();
    assert!(clean.conflicts.is_empty());
    assert_eq!(clean.candidate[A].node.source, Some(source("one")));
    assert!(clean.candidate[A].node.partial);
    right.entries.get_mut(A).unwrap().node.source = Some(source("two"));
    let conflict = compare(&base, &left, &right).unwrap();
    assert_eq!(conflict.conflicts.len(), 1);
    assert!(conflict.conflicts.iter().any(|s| s.ends_with("source")));
    assert!(conflict.candidate[A].node.partial);
}

#[test]
fn removed_edges_stay_removed_and_deleted_targets_conflict() {
    let mut base = fixture();
    let edge = |to: &str| Edge {
        from: A.into(),
        to: to.into(),
        relation: Relation::References,
        qualifier: None,
    };
    base.entries.get_mut(A).unwrap().links.insert(edge(B));
    let mut left = base.clone();
    let mut right = base.clone();
    left.entries.get_mut(A).unwrap().links.clear();
    right.entries.get_mut(A).unwrap().links.insert(edge(C));
    let clean = compare(&base, &left, &right).unwrap();
    assert_eq!(clean.candidate[A].links, BTreeSet::from([edge(C)]));
    left.entries.remove(C);
    assert!(!compare(&base, &left, &right).unwrap().conflicts.is_empty());
}

#[test]
fn incompatible_successors_or_inherited_policy_changes_stop_publication() {
    let base = fixture();
    let mut left = fixture();
    let mut right = fixture();
    for (tree, id) in [(&mut left, A), (&mut right, B)] {
        tree.entries.get_mut(id).unwrap().links.insert(Edge {
            from: id.into(),
            to: C.into(),
            relation: Relation::Supersedes,
            qualifier: None,
        });
    }
    right
        .entries
        .get_mut(B)
        .unwrap()
        .governance
        .as_mut()
        .unwrap()
        .policy
        .visibility = Visibility::Restricted;
    let result = compare(&base, &left, &right).unwrap();
    assert_eq!(result.conflicts.len(), 2);
}
