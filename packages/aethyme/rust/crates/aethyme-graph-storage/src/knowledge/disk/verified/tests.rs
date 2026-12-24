use super::*;
use aethyme_graph_schema::knowledge::{Visibility, domains::Policy};

const HOME: &str = "domain_public_0123456789";

/// A published catalogue of one domain and `documents` records, and its shard.
fn published(root: &Path, documents: usize) -> std::path::PathBuf {
    let mut snapshot = Snapshot {
        revision: "initial".into(),
        ..Default::default()
    };
    snapshot.manifest.schema_version = VERSION;
    let entry = |id: String, kind: Kind, home: Option<&str>| Entry {
        node: Node {
            id,
            kind,
            layer: Layer::Intent,
            home: home.map(str::to_owned),
            source: None,
            partial: false,
            profile: None,
        },
        governance: home.is_none().then(|| Domain {
            parent: None,
            policy: Policy {
                visibility: Visibility::Public,
                denied: BTreeSet::new(),
            },
        }),
        resource: None,
        terms: None,
        links: BTreeSet::new(),
    };
    let domain = entry(HOME.into(), Kind::Domain, None);
    snapshot.entries.insert(HOME.into(), domain);
    for number in 0..documents {
        let id = format!("document_doc{number:04}_0123456789");
        let document = entry(id.clone(), Kind::Document, Some(HOME));
        snapshot.entries.insert(id, document);
    }
    let (digest, bytes) = snapshot.shards().unwrap().pop_first().unwrap();
    let directory = root.join(".aethyme/knowledge");
    fs::create_dir_all(&directory).unwrap();
    let shard = directory.join(format!("{digest}.jsonl"));
    fs::write(&shard, bytes).unwrap();
    let manifest = codec::line(&snapshot.manifest).unwrap();
    fs::write(directory.join("manifest.json"), manifest).unwrap();
    shard
}

/// Load, and say whether every record had its canonical form checked.
fn read(root: &Path, cache: &Path) -> (Result<Snapshot>, bool) {
    drop(timing::take_timings());
    let snapshot = super::super::load(root, Some(cache.to_owned()));
    let spent = timing::take_timings();
    let checked = spent.iter().any(|(name, _)| *name == "knowledge_parse");
    (snapshot, checked)
}

#[test]
fn a_known_revision_reads_the_same_records_without_checking_them_again() {
    for documents in [64, 512] {
        let (root, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let cache = cache.path().join("verified");
        published(root.path(), documents);
        let full = super::super::load(root.path(), None).unwrap();
        for expected in [true, false, false] {
            let (snapshot, checked) = read(root.path(), &cache);
            let snapshot = snapshot.unwrap();
            assert_eq!(checked, expected, "{documents} records");
            assert_eq!(snapshot.entries, full.entries);
            assert_eq!(snapshot.manifest, full.manifest);
            assert_eq!(snapshot.revision, full.revision);
        }
    }
}

#[cfg(unix)]
#[test]
fn a_marker_never_admits_a_damaged_catalogue_or_a_damaged_marker() {
    let (root, host) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let cache = host.path().join("verified");
    let shard = published(root.path(), 8);
    let bytes = fs::read(&shard).unwrap();
    read(root.path(), &cache).0.unwrap();
    let refused = || assert!(read(root.path(), &cache).0.is_err());

    let mut edited = bytes.clone();
    edited[1] ^= 1;
    fs::write(&shard, edited).unwrap();
    refused();
    fs::remove_file(&shard).unwrap();
    refused();
    let elsewhere = host.path().join("copy");
    fs::write(&elsewhere, &bytes).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &shard).unwrap();
    refused();
    fs::remove_file(&shard).unwrap();
    fs::write(&shard, &bytes).unwrap();
    assert!(!read(root.path(), &cache).1);

    let marker = fs::read_dir(&cache)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let text = fs::read(&marker).unwrap();
    fs::write(&marker, "edited").unwrap();
    assert!(read(root.path(), &cache).1);
    fs::write(&elsewhere, &text).unwrap();
    fs::remove_file(&marker).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &marker).unwrap();
    assert!(read(root.path(), &cache).1);
}
