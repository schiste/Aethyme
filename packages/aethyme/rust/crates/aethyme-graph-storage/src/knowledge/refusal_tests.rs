//! What the store, the change rules, publication policy and reconciliation
//! refuse, and why.
use super::*;
use aethyme_graph_schema::knowledge::{
    Relation, SourceRange, Visibility,
    domains::Policy,
    profiles::{Actor, Applicability, Authority, Edition, Implementation, Provenance},
};
use std::fs;
use std::process::Command;

const HOME: &str = "domain_a_0123456789";
const OTHER: &str = "domain_b_0123456789";
const REQ: &str = "requirement_export_0123456789";
const DOC: &str = "document_guide_0123456789";

fn node(id: &str, kind: Kind, home: Option<&str>) -> Node {
    Node {
        id: id.into(),
        kind,
        layer: Layer::Intent,
        home: home.map(str::to_owned),
        source: None,
        partial: false,
        profile: None,
    }
}

fn domain(id: &str, parent: Option<&str>, denied: &[&str]) -> Entry {
    Entry {
        node: node(id, Kind::Domain, None),
        governance: Some(Domain {
            parent: parent.map(str::to_owned),
            policy: Policy {
                visibility: Visibility::Public,
                denied: denied.iter().map(|s| s.to_string()).collect(),
            },
        }),
        resource: None,
        terms: None,
        links: BTreeSet::new(),
    }
}

fn plain(id: &str, kind: Kind, home: &str) -> Entry {
    Entry {
        node: node(id, kind, Some(home)),
        governance: None,
        resource: None,
        terms: None,
        links: BTreeSet::new(),
    }
}

fn resource(id: &str, revision: &str) -> Resource {
    Resource {
        id: id.into(),
        revision: revision.into(),
        profiles: vec![],
        lifecycle: Lifecycle {
            visibility: Visibility::Public,
            editorial: Editorial::Draft,
            authority: Authority::Advisory,
            implementation: Implementation::NotApplicable,
            applicability: Applicability::Current,
        },
        provenance: Provenance {
            source: "docs/guide.md".into(),
            source_revision: "abc".into(),
            actor: Actor::Automation,
            rationale: "Selected public document excerpt".into(),
            rejected_alternatives: vec![],
        },
        evidence: vec![],
        editions: vec![Edition {
            language: "en".into(),
            edition: "1".into(),
            title: "Guide".into(),
            body: "Body".into(),
        }],
    }
}

/// A curated public excerpt, the only shape a refresh may replace.
fn excerpt(id: &str, kind: Kind, revision: &str) -> Entry {
    let mut entry = plain(id, kind, HOME);
    let resource = resource(id, revision);
    entry.node.source = Some(SourceRange {
        path: resource.provenance.source.clone(),
        revision: resource.provenance.source_revision.clone(),
        start_line: 1,
        end_line: 2,
    });
    entry.node.profile = Some(ProfileRef {
        id: id.into(),
        revision: revision.into(),
    });
    entry.resource = Some(resource);
    entry
}

fn snapshot(entries: Vec<Entry>) -> Snapshot {
    let mut snapshot = Snapshot {
        revision: "initial".into(),
        ..Default::default()
    };
    snapshot.manifest.schema_version = VERSION;
    for entry in entries {
        snapshot.entries.insert(entry.node.id.clone(), entry);
    }
    snapshot
}

fn create(entry: Entry) -> Change {
    Change::Create {
        entry: Box::new(entry),
    }
}

fn request(revision: &str, key: &str, changes: Vec<Change>) -> Request {
    Request {
        expected_revision: revision.into(),
        idempotency_key: key.into(),
        changes,
    }
}

fn link(from: &str, to: &str, relation: Relation) -> Edge {
    Edge {
        from: from.into(),
        to: to.into(),
        relation,
        qualifier: None,
    }
}

fn refused<T: std::fmt::Debug>(result: Result<T>, reason: &str) {
    assert_eq!(result.unwrap_err(), reason);
}

fn published(dir: &Path, entries: Vec<Entry>) -> String {
    let changes = entries.into_iter().map(create).collect();
    let current = load(dir).unwrap().revision;
    let key = format!("{dir:?}{current}");
    disk::transaction(dir, &request(&current, &key, changes), false, false)
        .unwrap()
        .revision
}

#[test]
fn changes_that_do_not_fit_the_current_record_are_refused() {
    let mut base = snapshot(vec![domain(HOME, None, &[])]);
    let document = excerpt(DOC, Kind::Document, "one");
    base.apply(&create(document.clone())).unwrap();
    refused(base.apply(&create(document.clone())), "duplicate identity");
    let propose = Change::Propose {
        entry: Box::new(excerpt(REQ, Kind::Requirement, "one")),
    };
    refused(base.apply(&propose), "proposal must be a draft proposal");
    let edge = link(DOC, HOME, Relation::References);
    let change = Change::Link { edge };
    assert!(base.apply(&change).unwrap().unwrap().starts_with("link "));
    assert_eq!(base.apply(&change).unwrap(), None);
    let mut changed = resource(DOC, "two");
    changed.lifecycle.editorial = Editorial::InReview;
    refused(
        base.apply(&Change::Amend {
            resource: Box::new(changed),
        }),
        "use transition for lifecycle changes",
    );
    let same = Change::Transition {
        id: DOC.into(),
        revision: "two".into(),
        lifecycle: resource(DOC, "one").lifecycle,
    };
    assert_eq!(base.apply(&same).unwrap(), None);
}

#[test]
fn a_refresh_replaces_only_a_versioned_excerpt_and_never_approves_new_wording() {
    let refresh = |old: &Entry, next: Entry| {
        let mut base = snapshot(vec![domain(HOME, None, &[]), old.clone()]);
        base.apply(&Change::RefreshDocument {
            entry: Box::new(next),
        })
    };
    let old = excerpt(DOC, Kind::Document, "one");
    let next = excerpt(DOC, Kind::Document, "two");
    assert_eq!(
        refresh(&old, next.clone()).unwrap().unwrap(),
        format!("refresh document {DOC}")
    );

    let not_excerpt = "only a versioned public excerpt can be refreshed";
    // Same profile revision, another kind, a test is not curated, partial.
    refused(refresh(&old, old.clone()), not_excerpt);
    let mut other = next.clone();
    other.node.kind = Kind::Test;
    refused(refresh(&old, other), not_excerpt);
    let mut partial = next.clone();
    partial.node.partial = true;
    refused(refresh(&old, partial), not_excerpt);
    let mut human = next.clone();
    human.resource.as_mut().unwrap().provenance.actor = Actor::Human;
    refused(refresh(&old, human), not_excerpt);
    let mut unsourced = next.clone();
    unsourced.node.source = None;
    refused(refresh(&old, unsourced), not_excerpt);

    let approve = |entry: &mut Entry| {
        let lifecycle = &mut entry.resource.as_mut().unwrap().lifecycle;
        lifecycle.editorial = Editorial::Approved;
        lifecycle.authority = Authority::Normative;
    };
    let mut approved = next.clone();
    approve(&mut approved);
    refused(refresh(&old, approved), "changed wording needs approval");
    let mut official = old.clone();
    approve(&mut official);
    let mut moved = next.clone();
    approve(&mut moved);
    assert!(refresh(&official, moved.clone()).is_ok());
    moved.resource.as_mut().unwrap().editions[0].body = "New".into();
    refused(refresh(&official, moved), "changed wording needs approval");

    // Unqualified references survive a refresh; other links are hand-made.
    let linked = |entry: &Entry, relation, qualifier: Option<&str>| {
        let mut entry = entry.clone();
        let mut edge = link(&entry.node.id, HOME, relation);
        edge.qualifier = qualifier.map(str::to_owned);
        entry.links.insert(edge);
        entry
    };
    let component = |revision| excerpt("component_c_0123456789", Kind::Component, revision);
    for relation in [Relation::References, Relation::Implements] {
        let old = linked(&component("one"), relation, None);
        assert!(refresh(&old, linked(&component("two"), relation, None)).is_ok());
    }
    let qualified = linked(&old, Relation::References, Some("why"));
    refused(refresh(&qualified, next.clone()), not_excerpt);
}

#[test]
fn candidates_need_the_base_revision_and_a_change() {
    let base = snapshot(vec![domain(HOME, None, &[])]);
    let context = policy::Context::default();
    let none = request("initial", "k", vec![]);
    refused(check_candidate(&base, &none, &context), "revision mismatch");
    let stale = request("old", "k", vec![create(domain(OTHER, None, &[]))]);
    refused(
        check_candidate(&base, &stale, &context),
        "revision mismatch",
    );
}

#[test]
fn transactions_refuse_empty_reused_and_no_op_requests() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let run = |request: &Request| disk::transaction(root, request, false, false);
    refused(run(&request("initial", " ", vec![])), "empty request");
    refused(run(&request("initial", "k", vec![])), "empty request");
    let first = request("initial", "k", vec![create(domain(HOME, None, &[]))]);
    let saved = run(&first).unwrap().revision;
    let reused = request("initial", "k", vec![create(domain(OTHER, None, &[]))]);
    refused(run(&reused), "idempotency key reused for another operation");
    let edge = Change::Link {
        edge: link(HOME, HOME, Relation::References),
    };
    let linked = run(&request(&saved, "l", vec![edge.clone()])).unwrap();
    let again = run(&request(&linked.revision, "m", vec![edge])).unwrap();
    assert!(again.diff.is_empty());
    assert_eq!(again.revision, linked.revision);
    assert_eq!(verify(root, &linked.revision).unwrap().entries.len(), 1);
    refused(
        verify(root, "other").map(|s| s.revision),
        "unexpected manifest revision",
    );
}

#[test]
fn serialized_requests_must_be_canonical_objects() {
    let original = request("initial", "k", vec![create(domain(HOME, None, &[]))]);
    let line = codec::line(&original).unwrap();
    let parsed = parse_request(&line).unwrap();
    assert_eq!(parsed.idempotency_key, "k");
    assert_eq!(codec::line(&parsed).unwrap(), line);
    refused(
        parse_request(&line[..line.len() - 1]).map(|_| ()),
        "missing terminal LF",
    );
    refused(codec::line(&1).map(|_| ()), "expected object");
    refused(
        codec::read::<Request>(b"{}\n").map(|_| ()),
        "unknown record type",
    );
}

#[test]
fn rebuilt_shards_must_match_their_manifest() {
    let read = |manifest: Manifest, blobs: BTreeMap<String, Vec<u8>>| {
        let bytes = codec::line(&manifest).unwrap();
        from_blobs(&bytes, |name| {
            blobs.get(name).cloned().ok_or_else(|| "no blob".into())
        })
        .map(|snapshot| snapshot.entries.len())
    };
    let manifest = |shards: &[(&str, &[u8])]| {
        let mut manifest = Manifest {
            schema_version: VERSION,
            ..Default::default()
        };
        let mut blobs = BTreeMap::new();
        for (domain, bytes) in shards {
            let hash = codec::digest(bytes);
            manifest.shards.insert(domain.to_string(), hash.clone());
            blobs.insert(format!("{hash}.jsonl"), bytes.to_vec());
        }
        (manifest, blobs)
    };
    let mut old = manifest(&[]).0;
    old.schema_version = VERSION + 1;
    refused(
        read(old, BTreeMap::new()),
        "upgrade client before opening authoritative inputs",
    );
    let mut bad = manifest(&[]).0;
    bad.shards.insert(HOME.into(), "../escape".into());
    refused(read(bad, BTreeMap::new()), "invalid shard digest");
    let (edited, mut blobs) = manifest(&[(HOME, b"x\n")]);
    blobs.values_mut().for_each(|bytes| bytes.push(b'\n'));
    refused(read(edited, blobs), "edited or empty shard");
    let (empty, blobs) = manifest(&[(HOME, b"")]);
    refused(read(empty, blobs), "edited or empty shard");

    let home = codec::line(&domain(HOME, None, &[])).unwrap();
    let (misfiled, blobs) = manifest(&[(OTHER, &home)]);
    refused(read(misfiled, blobs), "bad domain or record order");
    let twice = [home.clone(), home.clone()].concat();
    let (repeated, blobs) = manifest(&[(HOME, &twice)]);
    refused(read(repeated, blobs), "bad domain or record order");
    let in_home = codec::line(&plain(DOC, Kind::Document, HOME)).unwrap();
    let in_other = codec::line(&plain(DOC, Kind::Document, OTHER)).unwrap();
    let (split, blobs) = manifest(&[(HOME, &in_home), (OTHER, &in_other)]);
    refused(read(split, blobs), "duplicate stable ID");
}

/// A curated record of about `editions` times 60 kB; one string and one
/// record each stay inside the canonical JSON limits.
fn bulky(id: &str, editions: usize) -> Entry {
    let mut entry = excerpt(id, Kind::Document, "one");
    let resource = entry.resource.as_mut().unwrap();
    let template = resource.editions[0].clone();
    resource.editions = (0..editions)
        .map(|number| Edition {
            edition: number.to_string(),
            body: "a".repeat(60_000),
            ..template.clone()
        })
        .collect();
    entry
}

#[test]
fn oversized_files_and_shards_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join(".aethyme/knowledge");
    fs::create_dir_all(&store).unwrap();
    fs::File::create(store.join("manifest.json"))
        .unwrap()
        .set_len(32 * 1024 * 1024 + 1)
        .unwrap();
    refused(
        load(dir.path()).map(|s| s.revision),
        "knowledge file exceeds 32 MiB",
    );
    let large = bulky(DOC, 14);
    let mut entries = vec![domain(HOME, None, &[])];
    for number in 0..41 {
        let mut copy = large.clone();
        copy.node.id = format!("document_bulk{number:02}_0123456789");
        entries.push(copy);
    }
    let mut base = snapshot(vec![]);
    for entry in entries {
        base.entries.insert(entry.node.id.clone(), entry);
    }
    refused(base.shards(), "domain exceeds shard limit of 32 MiB");
}

#[test]
fn a_read_session_does_not_retain_more_than_its_budget() {
    let dir = tempfile::tempdir().unwrap();
    let revision = published(dir.path(), vec![domain(HOME, None, &[]), bulky(DOC, 10)]);
    let root = dir.path().canonicalize().unwrap();
    let _session = ReadSession::begin(&root);
    for _ in 0..2 {
        assert_eq!(load(&root).unwrap().revision, revision);
    }
}

#[test]
fn entries_must_keep_their_identity_home_and_profile() {
    let check = |entry: Entry, reason: &str| {
        let base = snapshot(vec![domain(HOME, None, &[]), entry]);
        refused(base.validate().map(|g| g.nodes.len()), reason);
    };
    let mut observed = plain(DOC, Kind::Document, HOME);
    observed.node.layer = Layer::Observed;
    check(observed, "invalid authored entry");
    let mut unprofiled = excerpt(DOC, Kind::Document, "one");
    unprofiled.node.profile = None;
    check(unprofiled, "profile identity or revision mismatch");
    let mut homeless = plain(DOC, Kind::Document, HOME);
    homeless.node.home = None;
    check(homeless, "missing home");
    check(plain(DOC, Kind::Document, OTHER), "invalid domain chain");
    let mut dangling = plain(DOC, Kind::Document, HOME);
    dangling.links.insert(link(DOC, REQ, Relation::References));
    check(dangling, "repair invalid links before publication");

    let mut base = snapshot(vec![]);
    base.entries.insert("other".into(), domain(HOME, None, &[]));
    refused(
        base.validate().map(|g| g.nodes.len()),
        "entry key diverged from stable identity",
    );
}

fn context() -> policy::Context {
    policy::Context {
        subject: "tree".into(),
        now_ms: 100,
        human_authorities: BTreeSet::from(["owner".into()]),
        ..Default::default()
    }
}

fn reasons(report: &policy::Report) -> Vec<&'static str> {
    report
        .findings
        .iter()
        .filter(|f| {
            !matches!(
                f.verdict,
                policy::Verdict::Pass | policy::Verdict::NotApplicable
            )
        })
        .map(|f| f.reason)
        .collect()
}

#[test]
fn evaluation_needs_a_trusted_context_and_valid_trees() {
    let base = snapshot(vec![domain(HOME, None, &[])]);
    let invalid = snapshot(vec![plain(DOC, Kind::Document, OTHER)]);
    let report = policy::evaluate(&base, &base, &policy::Context::default());
    assert_eq!(
        reasons(&report),
        ["missing trusted context or invalid base"]
    );
    assert!(!report.passes());
    let report = policy::evaluate(&invalid, &base, &context());
    assert_eq!(
        reasons(&report),
        ["missing trusted context or invalid base"]
    );
    let report = policy::evaluate(&base, &invalid, &context());
    assert_eq!(
        reasons(&report),
        ["invalid identity, shape, lifecycle, parent or edge"]
    );
}

#[test]
fn each_typed_relation_accepts_only_its_own_endpoints() {
    let ids = [
        ("concept_a_0123456789", Kind::Concept),
        ("concept_b_0123456789", Kind::Concept),
        ("test_t_0123456789", Kind::Test),
        (REQ, Kind::Requirement),
        ("component_c_0123456789", Kind::Component),
        ("evidence_e_0123456789", Kind::Evidence),
        (DOC, Kind::Document),
        ("section_s_0123456789", Kind::Section),
    ];
    let incompatible = |from: usize, relation: Relation, to: usize| {
        let mut entries = vec![domain(HOME, None, &[])];
        for (id, kind) in ids {
            entries.push(plain(id, kind, HOME));
        }
        let edge = link(ids[from].0, ids[to].0, relation);
        entries[from + 1].links.insert(edge);
        let candidate = snapshot(entries);
        candidate.validate().unwrap();
        let report = policy::evaluate(&candidate, &candidate, &context());
        reasons(&report).contains(&"invalid typed relation")
    };
    use Relation::*;
    for (from, relation, to) in [
        (0, References, 3),
        (0, Broader, 1),
        (0, Supersedes, 1),
        (2, Verifies, 3),
        (4, Implements, 3),
        (5, Supports, 3),
        (6, Contains, 7),
    ] {
        assert!(
            !incompatible(from, relation, to),
            "{from} {relation:?} {to}"
        );
    }
    for (from, relation, to) in [
        (0, Broader, 3),
        (0, Supersedes, 3),
        (6, Verifies, 3),
        (6, Implements, 3),
        (6, Supports, 3),
        (3, Contains, 7),
    ] {
        assert!(incompatible(from, relation, to), "{from} {relation:?} {to}");
    }
}

#[test]
fn a_requirement_without_a_product_record_fails_coverage() {
    let base = snapshot(vec![
        domain(HOME, None, &[]),
        plain(REQ, Kind::Requirement, HOME),
    ]);
    let report = policy::evaluate(&base, &base, &context());
    assert_eq!(reasons(&report), ["missing required product record"]);
}

#[test]
fn deletion_and_creation_under_a_denying_ancestor_need_approval() {
    let closed = domain(HOME, None, &["create"]);
    let base = snapshot(vec![closed.clone(), plain(DOC, Kind::Document, HOME)]);
    let deleted = snapshot(vec![closed.clone()]);
    let report = policy::evaluate(&base, &deleted, &context());
    assert_eq!(reasons(&report), ["deletion requires approval"]);
    assert!(report.review_required.contains(DOC));

    // A new record below a new subdomain is still below the denying domain.
    let added = snapshot(vec![
        closed,
        plain(DOC, Kind::Document, HOME),
        domain(OTHER, Some(HOME), &[]),
        plain(REQ, Kind::Concept, OTHER),
    ]);
    let added = {
        let mut added = added;
        let mut entry = added.entries.remove(REQ).unwrap();
        entry.node.id = "concept_new_0123456789".into();
        added.entries.insert(entry.node.id.clone(), entry);
        added
    };
    let report = policy::evaluate(&base, &added, &context());
    assert_eq!(reasons(&report), ["trusted ancestor disallows creation"; 2]);
    let mut approved = context();
    for id in [DOC, OTHER, "concept_new_0123456789"] {
        approved
            .approvals
            .insert(("tree".into(), id.into(), "owner".into()));
    }
    assert!(policy::evaluate(&base, &added, &approved).passes());
    assert!(policy::evaluate(&base, &deleted, &approved).passes());
}

#[test]
fn a_stray_or_unauthorized_exception_is_an_error() {
    let tree = snapshot(vec![domain(HOME, None, &[])]);
    let mut ctx = context();
    let exception = policy::Exception {
        rule: policy::Rule::Policy,
        target: HOME.into(),
        subject: "tree".into(),
        reviewer: "owner".into(),
        reason: "why".into(),
        expires_ms: 101,
    };
    ctx.exceptions.push(exception.clone());
    let report = policy::evaluate(&tree, &tree, &ctx);
    assert_eq!(reasons(&report), ["exception does not match a finding"]);
    ctx.exceptions[0] = policy::Exception {
        reviewer: "stranger".into(),
        ..exception
    };
    let report = policy::evaluate(&tree, &tree, &ctx);
    assert_eq!(
        reasons(&report),
        ["invalid, expired or out-of-scope exception"]
    );
}

#[test]
fn approval_is_refused_when_policy_blocks_the_transition() {
    let dir = tempfile::tempdir().unwrap();
    let mut claimed = excerpt(DOC, Kind::Document, "one");
    claimed.resource.as_mut().unwrap().lifecycle.implementation = Implementation::Shipped;
    let revision = published(dir.path(), vec![domain(HOME, None, &[]), claimed]);
    let ids = BTreeSet::from([DOC.to_string()]);
    refused(
        approve(dir.path(), &revision, &ids).map(|r| r.revision),
        "blocked by policy",
    );
    assert_eq!(load(dir.path()).unwrap().revision, revision);
    refused(
        approve(dir.path(), &revision, &BTreeSet::from([REQ.to_string()])).map(|r| r.revision),
        "missing resource",
    );
}

#[test]
fn reconciliation_reports_collisions_and_removals() {
    let home = domain(HOME, None, &[]);
    let doc = plain(DOC, Kind::Document, HOME);
    let mut partial = doc.clone();
    partial.node.partial = true;
    let conflicts = |base: Vec<Entry>, ours: Vec<Entry>, theirs: Vec<Entry>| {
        let review =
            reconcile::compare(&snapshot(base), &snapshot(ours), &snapshot(theirs)).unwrap();
        (review.conflicts, review.changes)
    };
    let (found, _) = conflicts(
        vec![home.clone()],
        vec![home.clone(), doc.clone()],
        vec![home.clone(), partial.clone()],
    );
    assert_eq!(found, BTreeSet::from([format!("{DOC}.collision")]));
    let (found, _) = conflicts(
        vec![home.clone(), doc.clone()],
        vec![home.clone(), partial.clone()],
        vec![home.clone()],
    );
    assert_eq!(found, BTreeSet::from([format!("{DOC}.remove-versus-use")]));
    let (found, changes) = conflicts(
        vec![home.clone(), doc.clone()],
        vec![home.clone(), doc.clone()],
        vec![home.clone()],
    );
    assert!(found.is_empty());
    assert_eq!(changes, BTreeSet::from([format!("remove {DOC}")]));
}

#[test]
fn concurrent_edits_of_one_record_merge_field_by_field() {
    let home = domain(HOME, None, &[]);
    let old = excerpt(DOC, Kind::Document, "one");
    let mut base = vec![home.clone(), old.clone(), plain(REQ, Kind::Concept, HOME)];
    base[2].node.id = "concept_c_0123456789".into();
    let target = base[2].node.id.clone();
    let qualified = |entry: &Entry, qualifier: &str| {
        let mut entry = entry.clone();
        let mut edge = link(DOC, &target, Relation::References);
        edge.qualifier = Some(qualifier.into());
        entry.links.insert(edge);
        entry
    };
    let mut left = excerpt(DOC, Kind::Document, "left");
    left.resource.as_mut().unwrap().editions[0].body = "Left".into();
    let mut right = excerpt(DOC, Kind::Document, "right");
    right.resource.as_mut().unwrap().provenance.rationale = "Right".into();
    let with = |entry: Entry| {
        let mut entries = base.clone();
        entries[1] = entry;
        snapshot(entries)
    };
    let review = reconcile::compare(
        &snapshot(base.clone()),
        &with(qualified(&left, "a")),
        &with(qualified(&right, "b")),
    )
    .unwrap();
    let merged = &review.candidate[DOC];
    let resource = merged.resource.as_ref().unwrap();
    assert_eq!(resource.editions[0].body, "Left");
    assert_eq!(resource.provenance.rationale, "Right");
    // Neither side's revision is reused for the combination.
    assert_eq!(resource.revision.len(), 64);
    assert_eq!(
        merged.node.profile.as_ref().unwrap().revision,
        resource.revision
    );
    let qualifier = format!("{DOC}.qualifier.References.{target}");
    assert!(
        review.conflicts.contains(&qualifier),
        "{:?}",
        review.conflicts
    );
}

const PROBE: &str = "AETHYME_KNOWLEDGE_TEST_PROBE";

fn tree<'a>(root: &'a Path, revision: &'a str) -> reconcile::Tree<'a> {
    reconcile::Tree { root, revision }
}

/// Runs only in the child that `gated_operations_run_when_enabled` starts,
/// where the K2 and K5 switches are set.
#[test]
fn gated_probe() {
    if std::env::var_os(PROBE).is_none() {
        return;
    }
    let base_dir = tempfile::tempdir().unwrap();
    let ours_dir = tempfile::tempdir().unwrap();
    let theirs_dir = tempfile::tempdir().unwrap();
    let home = || create(domain(HOME, None, &[]));
    let start = |root: &Path| {
        mutate(root, &request("initial", "home", vec![home()]), false)
            .unwrap()
            .revision
    };
    let (base, ours) = (start(base_dir.path()), start(ours_dir.path()));
    let theirs = start(theirs_dir.path());
    let add = |root: &Path, revision: &str, key: &str, title: &str| {
        let mut entry = plain(DOC, Kind::Document, HOME);
        entry.node.partial = title == "partial";
        mutate(root, &request(revision, key, vec![create(entry)]), false)
            .unwrap()
            .revision
    };
    let theirs = add(theirs_dir.path(), &theirs, "add", "plain");
    let merge = |ours: &str, theirs: &str, key: &str, dry: bool| {
        reconcile::integrate(
            tree(base_dir.path(), &base),
            tree(ours_dir.path(), ours),
            tree(theirs_dir.path(), theirs),
            key,
            dry,
        )
    };
    refused(
        merge(&ours, &theirs, " ", false).map(|_| ()),
        "empty request key",
    );
    refused(
        merge("stale", &theirs, "m", false).map(|_| ()),
        "stale local revision",
    );
    let done = merge(&ours, &theirs, "m", false).unwrap();
    let merged = done.receipt.unwrap();
    assert_eq!(load(ours_dir.path()).unwrap().revision, merged.revision);
    let repeat = merge(&ours, &theirs, "m", false).unwrap().receipt.unwrap();
    assert!(repeat.duplicate);
    refused(
        merge("changed", &theirs, "m", false).map(|_| ()),
        "idempotency key conflict",
    );
    // Two different records under one identity are a conflict, not a merge.
    let clash = tempfile::tempdir().unwrap();
    let seeded = start(clash.path());
    let seeded = add(clash.path(), &seeded, "other", "partial");
    let blocked = reconcile::integrate(
        tree(base_dir.path(), &base),
        tree(ours_dir.path(), &merged.revision),
        tree(clash.path(), &seeded),
        "clash",
        false,
    )
    .unwrap();
    assert!(blocked.receipt.is_none());
    assert!(!blocked.review.conflicts.is_empty());
    assert_eq!(load(ours_dir.path()).unwrap().revision, merged.revision);
    // "add" now names a different operation on each side.
    let diverged = add(base_dir.path(), &base, "scratch", "plain");
    assert_ne!(diverged, base);
    let other = tempfile::tempdir().unwrap();
    let seeded = start(other.path());
    let seeded = add(other.path(), &seeded, "add", "partial");
    refused(
        reconcile::integrate(
            tree(base_dir.path(), &diverged),
            tree(ours_dir.path(), &merged.revision),
            tree(other.path(), &seeded),
            "n",
            false,
        )
        .map(|_| ()),
        "divergent operation history",
    )
}

#[test]
fn gated_operations_refuse_without_their_switches() {
    if std::env::var_os("AETHYME_KNOWLEDGE_K2").is_some() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let change = request("initial", "k", vec![create(domain(HOME, None, &[]))]);
    refused(
        mutate(dir.path(), &change, false).map(|_| ()),
        "knowledge mutations disabled",
    );
    let at = || tree(dir.path(), "initial");
    refused(
        reconcile::integrate(at(), at(), at(), "k", false).map(|_| ()),
        "integration disabled",
    );
    assert!(!dir.path().join(".aethyme").exists());
}

#[test]
fn gated_operations_run_when_enabled() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "knowledge::refusal_tests::gated_probe"])
        .env(PROBE, "1")
        .env("AETHYME_KNOWLEDGE_K2", "1")
        .env("AETHYME_KNOWLEDGE_K5", "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("1 passed"), "{text}");
}

#[test]
fn approval_publishes_in_an_isolated_tree_and_in_a_linked_worktree() {
    for linked in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let revision = published(
            dir.path(),
            vec![domain(HOME, None, &[]), excerpt(DOC, Kind::Document, "one")],
        );
        if linked {
            fs::write(dir.path().join(".git"), "gitdir: elsewhere\n").unwrap();
        }
        let ids = BTreeSet::from([DOC.to_string()]);
        let receipt = approve(dir.path(), &revision, &ids).unwrap();
        let entry = &load(dir.path()).unwrap().entries[DOC];
        let lifecycle = &entry.resource.as_ref().unwrap().lifecycle;
        assert_eq!(lifecycle.editorial, Editorial::Approved);
        assert_eq!(lifecycle.authority, Authority::Normative);
        assert_ne!(receipt.revision, revision);
    }
}
