use super::*;
use aethyme_graph_schema::knowledge::{Visibility, domains::Policy};

#[test]
#[cfg(unix)]
fn reads_every_shard_and_releases_generation() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let dir = root.join(".aethyme/knowledge");
    let id = "domain_public_0123456789".to_string();
    let mut snap = Snapshot {
        revision: "initial".into(),
        ..Default::default()
    };
    snap.manifest.schema_version = VERSION;
    snap.entries.insert(
        id.clone(),
        Entry {
            node: Node {
                id,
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
                    visibility: Visibility::Public,
                    denied: BTreeSet::new(),
                },
            }),
            resource: None,
            terms: None,
            links: BTreeSet::new(),
        },
    );
    let mut shard = snap.shards().unwrap();
    let (digest, bytes) = shard.pop_first().unwrap();
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{digest}.jsonl"));
    fs::write(&path, &bytes).unwrap();
    let manifest = dir.join("manifest.json");
    fs::write(&manifest, codec::line(&snap.manifest).unwrap()).unwrap();
    let guard = ReadSession::begin(root);
    let revision = load(root, None).unwrap().revision;
    assert_eq!(load(root, None).unwrap().revision, revision);
    assert!(LAST.with_borrow(Option::is_some));
    let mut damaged = bytes.clone();
    damaged[1] ^= 1;
    fs::write(&path, damaged).unwrap();
    assert!(load(root, None).is_err());
    assert!(LAST.with_borrow(Option::is_none));
    fs::write(&path, bytes).unwrap();
    assert_eq!(load(root, None).unwrap().revision, revision);
    snap.manifest.shards.clear();
    fs::write(&manifest, codec::line(&snap.manifest).unwrap()).unwrap();
    assert!(load(root, None).unwrap().entries.is_empty());
    drop(guard);
    assert!(LAST.with_borrow(Option::is_none));
}
