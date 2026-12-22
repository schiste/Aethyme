use super::*;
use aethyme_graph_schema::knowledge::{Relation, Visibility, domains::Policy};
use std::fs;

fn domain(id: &str) -> Change {
    Change::Create {
        entry: Box::new(Entry {
            node: Node {
                id: id.into(),
                kind: Kind::Domain,
                layer: Layer::Intent,
                home: None,
                source: None,
                partial: false,
                profile: None,
            },
            governance: Some(Domain {
                parent: None,
                policy: Policy {
                    visibility: Visibility::Internal,
                    denied: BTreeSet::new(),
                },
            }),
            resource: None,
            terms: None,
            links: BTreeSet::new(),
        }),
    }
}

#[test]
fn canonical_json_is_a_fixed_point() {
    let value = serde_json::json!({"\u{fb01}":"x","😀":"e\u{301}","a":1});
    let line = codec::line(&value).unwrap();
    assert_eq!(
        String::from_utf8(line.clone()).unwrap(),
        "{\"a\":1,\"😀\":\"e\u{301}\",\"ﬁ\":\"x\"}\n"
    );
    assert_eq!(codec::read::<serde_json::Value>(&line).unwrap(), value);
    for invalid in [
        "{\"a\":1,\"a\":1}\n",
        "{\"a\":9007199254740992}\n",
        "{}",
        "{}\r\n",
        "{\"b\":1,\"a\":2}\n",
    ] {
        assert!(codec::read::<serde_json::Value>(invalid.as_bytes()).is_err());
    }
}

#[cfg(unix)]
#[test]
fn interruption_keeps_old_generation_and_retry_is_idempotent() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let a = "domain_a_0123456789";
    let b = "domain_b_0123456789";
    let request = Request {
        expected_revision: "initial".into(),
        idempotency_key: "one".into(),
        changes: vec![domain(a), domain(b)],
    };
    let plan = disk::transaction(root, &request, true, false).unwrap();
    assert_eq!(plan.records_rewritten, 2);
    assert!(!root.join(".aethyme").exists());
    let saved = disk::transaction(root, &request, false, false).unwrap();
    assert_eq!(plan.revision, saved.revision);
    let next = Request {
        expected_revision: saved.revision.clone(),
        idempotency_key: "two".into(),
        changes: vec![
            domain("domain_c_0123456789"),
            Change::Link {
                edge: Edge {
                    from: a.into(),
                    to: b.into(),
                    relation: Relation::References,
                    qualifier: None,
                },
            },
        ],
    };
    assert_eq!(
        disk::transaction(root, &next, false, true).unwrap_err(),
        "interrupted before manifest publication"
    );
    assert_eq!(load(root).unwrap().revision, saved.revision);
    let after = disk::transaction(root, &next, false, false).unwrap();
    assert_eq!(after.records_rewritten, 2);
    assert!(
        disk::transaction(root, &next, false, false)
            .unwrap()
            .duplicate
    );
    let snapshot = load(root).unwrap();
    assert_eq!(snapshot.validate().unwrap().nodes.len(), 3);
    let mut stale = next.clone();
    stale.idempotency_key = "three".into();
    assert_eq!(
        disk::transaction(root, &stale, false, false).unwrap_err(),
        "revision mismatch"
    );
    let dir = root.join(".aethyme/knowledge");
    let clone = tempfile::tempdir().unwrap();
    let dest = clone.path().join(".aethyme/knowledge");
    fs::create_dir_all(&dest).unwrap();
    fs::copy(dir.join("manifest.json"), dest.join("manifest.json")).unwrap();
    for hash in snapshot.manifest.shards.values() {
        let name = format!("{hash}.jsonl");
        fs::copy(dir.join(&name), dest.join(&name)).unwrap();
    }
    assert_eq!(load(clone.path()).unwrap().entries, snapshot.entries);
    fs::write(
        dest.join(format!("{}.jsonl", snapshot.manifest.shards[a])),
        b"{}\n",
    )
    .unwrap();
    assert!(load(clone.path()).is_err());
}

#[test]
fn propose_amend_and_transition_require_matching_profiles() {
    use aethyme_graph_schema::knowledge::profiles::{
        Actor, Applicability, Authority, Edition, Implementation, Provenance,
    };
    let mut snapshot = Snapshot::default();
    let home = "domain_a_0123456789";
    snapshot.apply(&domain(home)).unwrap();
    let id = "requirement_export_0123456789".to_string();
    let mut resource = Resource {
        id: id.clone(),
        revision: "one".into(),
        profiles: vec![Profile::Proposal("Keep Unicode".into())],
        lifecycle: Lifecycle {
            visibility: Visibility::Internal,
            editorial: Editorial::Draft,
            authority: Authority::Advisory,
            implementation: Implementation::Unimplemented,
            applicability: Applicability::Current,
        },
        provenance: Provenance {
            source: "spec.md".into(),
            source_revision: "abc".into(),
            actor: Actor::Human,
            rationale: "Preserve labels".into(),
            rejected_alternatives: vec![],
        },
        evidence: vec![],
        editions: vec![Edition {
            language: "en".into(),
            edition: "1".into(),
            title: "Export".into(),
            body: "CSV".into(),
        }],
    };
    let entry = Entry {
        node: Node {
            id: id.clone(),
            kind: Kind::Requirement,
            home: Some(home.into()),
            source: None,
            layer: Layer::Intent,
            partial: false,
            profile: Some(ProfileRef {
                id: id.clone(),
                revision: resource.revision.clone(),
            }),
        },
        governance: None,
        terms: None,
        resource: Some(resource.clone()),
        links: BTreeSet::new(),
    };
    snapshot
        .apply(&Change::Propose {
            entry: Box::new(entry),
        })
        .unwrap();
    resource.editions[0].body = "JSONL".into();
    assert!(
        snapshot
            .apply(&Change::Amend {
                resource: Box::new(resource.clone())
            })
            .is_err()
    );
    resource.revision = "two".into();
    let amend = Change::Amend {
        resource: Box::new(resource.clone()),
    };
    assert!(snapshot.apply(&amend).unwrap().is_some());
    assert!(snapshot.apply(&amend).unwrap().is_none());
    resource.lifecycle.editorial = Editorial::Approved;
    resource.lifecycle.authority = Authority::Normative;
    snapshot
        .apply(&Change::Transition {
            id: id.clone(),
            revision: "three".into(),
            lifecycle: resource.lifecycle,
        })
        .unwrap();
    assert!(snapshot.validate().is_ok());
    assert!(
        snapshot.entries[&id]
            .resource
            .as_ref()
            .unwrap()
            .authoritative()
    );
}
