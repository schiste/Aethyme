use super::*;
use aethyme_graph_schema::knowledge::{Visibility, domains::Policy};
use tempfile::TempDir;

fn fixture(ids: &[&str]) -> (TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let changes = ids
        .iter()
        .map(|id| Change::Create {
            entry: Box::new(Entry {
                node: Node {
                    id: id.to_string(),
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
            }),
        })
        .collect();
    let request = Request {
        expected_revision: "initial".into(),
        idempotency_key: ids.join("-"),
        changes,
    };
    let revision = disk::transaction(dir.path(), &request, false, false)
        .unwrap()
        .revision;
    (dir, revision)
}

fn tree(item: &(TempDir, String)) -> Tree<'_> {
    Tree {
        root: item.0.path(),
        revision: &item.1,
    }
}

#[test]
fn offline_plan_and_stale_publish() {
    let base = fixture(&["domain_a_0123456789"]);
    let ours = fixture(&["domain_a_0123456789", "domain_b_0123456789"]);
    let theirs = fixture(&["domain_a_0123456789", "domain_c_0123456789"]);
    let plan = integrate(tree(&base), tree(&ours), tree(&theirs), "merge", true).unwrap();
    assert!(plan.review.conflicts.is_empty());
    assert_eq!(plan.review.candidate.len(), 3);
    let mut stale = verify(ours.0.path(), &ours.1).unwrap();
    let mut current = stale.clone();
    current.entries = plan.review.candidate;
    disk::publish(
        ours.0.path(),
        &mut current,
        &mut Receipt::default(),
        false,
        false,
    )
    .unwrap();
    assert_eq!(
        disk::publish(
            ours.0.path(),
            &mut stale,
            &mut Receipt::default(),
            false,
            false
        )
        .unwrap_err(),
        "publication race: reload and reconcile"
    );
    assert_eq!(load(ours.0.path()).unwrap().entries.len(), 3);
}
