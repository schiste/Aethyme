//! Projection, ranking, traversal and drift on records built in memory.
use super::super::*;
use crate::knowledge_service::test_support::{domain, record, snapshot};
use aethyme_graph_schema::knowledge::{
    Edge, Relation, Visibility,
    profiles::{Applicability, Authority, Editorial, Evidence, Implementation},
};

fn edit(mut entry: store::Entry, change: impl FnOnce(&mut store::Entry)) -> store::Entry {
    change(&mut entry);
    entry
}

fn link(entry: &mut store::Entry, to: &str, relation: Relation) {
    let from = entry.node.id.clone();
    entry.links.insert(Edge {
        from,
        to: to.into(),
        relation,
        qualifier: None,
    });
}

fn approve(entry: &mut store::Entry) {
    let lifecycle = &mut entry.resource.as_mut().unwrap().lifecycle;
    lifecycle.editorial = Editorial::Approved;
    lifecycle.authority = Authority::Normative;
}

fn fact<'a>(catalog: &'a Catalog, id: &str) -> Option<&'a Fact> {
    catalog.facts.iter().find(|f| f.item.id == id)
}

fn states() -> Snapshot {
    let mut snapshot = snapshot(vec![
        edit(record("ruled", "Ruled", "body"), |e| {
            approve(e);
            e.terms = Some(
                serde_json::from_value(json!({"preferred":{"en":"Rule"},"aliases":["R1"],
                    "historical":["OldName"],"external":["EXT-1"]}))
                .unwrap(),
            );
            link(e, "gap", Relation::References);
            link(e, "secret", Relation::References);
            e.resource
                .as_mut()
                .unwrap()
                .provenance
                .rejected_alternatives = vec!["a".repeat(200)];
        }),
        edit(record("gap", "Gap", "body"), |e| {
            e.resource.as_mut().unwrap().lifecycle.implementation = Implementation::Unimplemented;
        }),
        edit(record("claimed", "Claimed", "body"), |e| {
            e.resource.as_mut().unwrap().lifecycle.implementation = Implementation::Shipped;
        }),
        edit(record("proven", "Proven", "body"), |e| {
            let resource = e.resource.as_mut().unwrap();
            resource.lifecycle.implementation = Implementation::Shipped;
            resource.evidence.push(Evidence {
                evidence_id: "e".into(),
                resource_revision: "one".into(),
                implementation_revision: "two".into(),
                passed: true,
                visibility: Visibility::Public,
            });
        }),
        edit(record("replaced", "Replaced", "body"), approve),
        edit(record("newer", "Newer", "body"), |e| {
            link(e, "replaced", Relation::Supersedes);
        }),
        edit(record("withdrawn", "Withdrawn", "body"), |e| {
            e.resource.as_mut().unwrap().lifecycle.editorial = Editorial::Withdrawn;
        }),
        edit(record("past", "Past", "body"), |e| {
            e.resource.as_mut().unwrap().lifecycle.applicability = Applicability::Historical;
        }),
        edit(record("floating", "Floating", "body"), |e| {
            approve(e);
            e.node.source = None;
        }),
        edit(record("secret", "Secret", "body"), |e| {
            e.resource.as_mut().unwrap().lifecycle.visibility = Visibility::Private;
        }),
        edit(record("unhomed", "Unhomed", "body"), |e| e.node.home = None),
        edit(record("orphan", "Orphan", "body"), |e| {
            e.node.home = Some("nowhere".into());
        }),
        edit(record("blocked", "Blocked", "body"), |e| {
            e.node.home = Some("closed".into());
        }),
    ]);
    // `closed` is a private domain: everything homed there stays private.
    let mut closed = domain("closed");
    closed.governance.as_mut().unwrap().policy.visibility = Visibility::Private;
    snapshot.entries.insert("closed".into(), closed);
    snapshot
}

#[test]
fn projection_hides_what_is_not_permitted_and_states_what_is_stale() {
    let snapshot = states();
    let catalog = project::visible(&snapshot);
    for hidden in ["secret", "unhomed", "orphan", "blocked"] {
        assert!(fact(&catalog, hidden).is_none(), "{hidden}");
    }
    let state = |id: &str| {
        let f = fact(&catalog, id).unwrap();
        (f.state, f.authoritative, f.item.historical)
    };
    assert_eq!(state("ruled"), ("current", true, false));
    assert_eq!(state("gap"), ("unknown", false, false));
    assert_eq!(state("replaced"), ("archived", false, true));
    assert_eq!(state("withdrawn"), ("archived", false, true));
    assert_eq!(state("past"), ("archived", false, true));
    // Approved without a source is never authoritative.
    assert_eq!(state("floating"), ("current", false, false));

    let ruled = fact(&catalog, "ruled").unwrap();
    assert_eq!(ruled.item.references, ["gap".to_owned()].into());
    assert_eq!(ruled.item.fields["edge:gap"], "references");
    assert_eq!(ruled.item.fields["rejected"], "a".repeat(120));
    assert_eq!(ruled.item.fields["historic:OldName"], "ruled");
    assert_eq!(
        ruled.aliases,
        ["EXT-1", "OldName", "R1", "Rule"].map(String::from).into()
    );
    let gap = |id: &str| fact(&catalog, id).unwrap().item.fields.get("gap").cloned();
    assert_eq!(gap("gap").as_deref(), Some("missing_implementation"));
    assert_eq!(gap("claimed").as_deref(), Some("unsupported_release"));
    assert_eq!(gap("proven"), None);
    let floating = fact(&catalog, "floating").unwrap();
    assert!(floating.item.fields.contains_key("unlocated"));
    assert_eq!(
        (floating.item.start, floating.item.path.as_str()),
        (1, "docs/floating.md")
    );
    assert!(catalog.excluded.contains("docs/secret.md"));

    let private = project::scoped(&snapshot, Visibility::Private);
    assert!(fact(&private, "secret").is_some());
    let public = project::public_ids(&snapshot);
    assert!(public.contains("ruled") && !public.contains("past") && !public.contains("secret"));

    let health = health(&snapshot);
    assert_eq!(health["samples"], 9);
    assert_eq!(health["current"], 1);
    assert_eq!(health["archived"], 3);
    assert_eq!(health["disputed"], 2);
    assert_eq!(health["unknown"], 3);
    assert_eq!(health["inventory"]["unlocated"], 1);
    assert_eq!(
        health["reasons"],
        json!([
            "authority_or_source_unknown",
            "implementation_or_evidence_gap"
        ])
    );

    let row = rank::search(&catalog, "floating", "read", 1)["citations"][0].clone();
    assert!(row["start_line"].is_null() && row["end_line"].is_null());
    let row = rank::search(&catalog, "claimed", "read", 1)["citations"][0].clone();
    assert_eq!(row["status"], "disputed");
    let row = rank::search(&catalog, "R1", "read", 1)["citations"][0].clone();
    assert_eq!(row["id"], "ruled");
    assert_eq!(row["rejected_alternative"], "a".repeat(120));
}

fn native_fact(path: &str, text: &str, origin: &'static str) -> Fact {
    let item = aethyme_producers::native::discover(path, text).remove(0);
    Fact {
        item,
        revision: "r".into(),
        language: "und".into(),
        origin,
        state: "unknown",
        authoritative: false,
        aliases: BTreeSet::new(),
    }
}

fn plain(id: &str, references: &[&str]) -> Fact {
    let mut fact = native_fact("x.md", "# X\nbody", "declared");
    fact.item.id = id.into();
    fact.item.references = references.iter().map(|s| (*s).to_owned()).collect();
    fact
}

#[test]
fn traversal_is_bounded_and_says_when_it_stopped() {
    let chain = |facts| Catalog {
        facts,
        ..Default::default()
    };
    let seeds = BTreeSet::from([0]);
    let c = chain(vec![
        plain("a", &["b"]),
        plain("b", &["c"]),
        plain("c", &[]),
    ]);
    assert_eq!(walk::expand(&c, &seeds, "neighborhood").via.len(), 1);
    assert_eq!(walk::expand(&c, &seeds, "why").via[&2], (1, 2, false));
    assert!(walk::expand(&c, &seeds, "read").via.is_empty());
    assert!(walk::expand(&c, &BTreeSet::new(), "why").via.is_empty());

    let absent: Vec<String> = (0..4097).map(|n| format!("x{n}")).collect();
    let many: Vec<&str> = absent.iter().map(String::as_str).collect();
    let over = chain(vec![plain("a", &many), plain("c", &[])]);
    assert!(walk::expand(&over, &seeds, "why").truncated);
    // One link to a name that thousands of records share spends it too.
    let mut fan = vec![plain("a", &["twin"])];
    fan.extend((0..4097).map(|_| plain("twin", &[])));
    assert!(walk::expand(&chain(fan), &seeds, "why").truncated);

    let targets: Vec<String> = (0..300).map(|n| format!("t{n}")).collect();
    let names: Vec<&str> = targets.iter().map(String::as_str).collect();
    let mut wide = vec![plain("a", &names)];
    wide.extend(names.iter().map(|name| plain(name, &[])));
    let c = chain(wide);
    let found = walk::expand(&c, &seeds, "why");
    assert!(found.truncated);
    assert_eq!(found.via.len(), 255);
    assert!(walk::expand(&c, &(0..300).collect(), "why").truncated);

    // A neighbour reached through a record without an ID is named by path.
    let mut parent = native_fact("guide.md", "# Guide\nbody", "native");
    parent.item.id.clear();
    parent.item.references = ["b".to_owned()].into();
    let c = chain(vec![parent, plain("b", &[])]);
    let found = walk::expand(&c, &seeds, "impact");
    let mut row = json!({});
    walk::explain(&c, 1, &found, &mut row);
    assert_eq!(
        row["via"],
        json!({"id":"guide.md","hops":1,"direction":"outgoing","relation":"references"})
    );
}

#[test]
fn drift_reports_each_disagreement_once_within_its_limit() {
    let mut ruled = plain("rule", &[]);
    ruled.authoritative = true;
    ruled
        .item
        .fields
        .insert("historic:OldName".into(), "rule".into());
    let mut note = native_fact("note.md", "# Note\nUse OldName and OldName", "native");
    note.item.references = ["rule".to_owned()].into();
    let inventory = |status: &str, path: &str, owner: Option<&str>| {
        let mut f = native_fact(path, "# Inventory\nrow", "native");
        f.item.kind = "inventory";
        f.item.id = "BOX-1".into();
        f.item.owner = owner.map(str::to_owned);
        f.item.fields.insert("status".into(), status.into());
        f
    };
    let mut unlocated = plain("loose", &[]);
    unlocated
        .item
        .fields
        .insert("unlocated".into(), String::new());
    unlocated
        .item
        .fields
        .insert("gap".into(), "unsupported_release".into());
    let c = Catalog {
        facts: vec![
            ruled,
            note,
            inventory("done", "a.md", Some("me")),
            inventory("missing", "b.md", None),
            unlocated,
        ],
        ..Default::default()
    };
    let report = drift::assess(&c, "*", 32);
    let reasons: Vec<&str> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["reason"].as_str().unwrap())
        .collect();
    for reason in [
        "historical_term",
        "ownership_unknown",
        "missing_implementation",
        "disputed_status",
        "source_unknown",
        "unsupported_release",
    ] {
        assert!(reasons.contains(&reason), "{reason}: {reasons:?}");
    }
    assert_eq!(report["edits"], 0);
    let capped = drift::assess(&c, "*", 1);
    assert_eq!(capped["findings"].as_array().unwrap().len(), 1);
    assert!(capped["omitted"].as_u64().unwrap() > 0);
    // Scoped to one record, only its own findings remain.
    let scoped = drift::assess(&c, "loose", 32);
    assert_eq!(scoped["findings"].as_array().unwrap().len(), 2);
}

#[test]
fn large_rows_are_dropped_and_counted_instead_of_overflowing() {
    let facts = (0..32)
        .map(|n| {
            let mut f = plain(&format!("row{n}"), &[]);
            f.item.title = "shared".into();
            f.item.text = "é".repeat(1500);
            f.origin = "declared";
            f
        })
        .collect();
    let c = Catalog {
        facts,
        ..Default::default()
    };
    let out = rank::search(&c, "shared", "why", 32);
    let shown = out["citations"].as_array().unwrap().len();
    assert!(shown < 32);
    assert_eq!(out["omitted"], 32 - shown);
    assert!(out["citation_bytes"].as_u64().unwrap() <= 8192);
    let none = rank::search(&c, "absent", "read", 5);
    assert_eq!(none["trust_policy"]["safe_to_use_as_navigation"], false);
}

#[test]
fn native_matches_rank_identifiers_above_ordinary_text() {
    let mut target = native_fact("lib.md", "# Lease table\nholds paths", "native");
    target.item.id = "LEASE-1".into();
    let mut citing = native_fact("use.md", "# Use\nsee it", "native");
    citing.item.references = ["LEASE-1".to_owned()].into();
    let mut words = native_fact("other.md", "# Other\nlease-1 is mentioned", "native");
    words.item.id.clear();
    let mut c = Catalog {
        facts: vec![words, citing, target],
        ..Default::default()
    };
    let order = |c: &Catalog, q: &str| -> Vec<String> {
        rank::search(c, q, "search", 8)["citations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["path"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(order(&c, "LEASE-1")[..2], ["lib.md", "use.md"]);
    c.scan.indexed = true;
    assert_eq!(order(&c, "lease-1")[0], "lib.md");
}

#[test]
fn bounded_reads_count_every_file_they_refuse() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    std::fs::write(base.join("ok.md"), "fine").unwrap();
    std::fs::write(base.join("big.md"), "x".repeat(256 * 1024 + 1)).unwrap();
    std::fs::write(base.join("bin.md"), [0xff, 0xfe]).unwrap();
    std::fs::write(base.join("gen.md"), "DO NOT EDIT\nbody").unwrap();
    std::fs::create_dir(base.join("dir.md")).unwrap();
    std::os::unix::fs::symlink("ok.md", base.join("link.md")).unwrap();
    let mut scan = native_scan::Scan::default();
    assert_eq!(scan.read(&base, "ok.md").as_deref(), Some("fine"));
    for refused in [
        "big.md",
        "bin.md",
        "gen.md",
        "dir.md",
        "link.md",
        "absent.md",
    ] {
        assert_eq!(scan.read(&base, refused), None, "{refused}");
    }
    assert_eq!(
        (
            scan.files_read,
            scan.file_limit,
            scan.filtered,
            scan.unreadable
        ),
        (1, 1, 1, 4)
    );
    scan.bytes_read = native_scan::TOTAL_LIMIT - 1;
    assert_eq!(scan.read(&base, "ok.md"), None);
    assert_eq!(scan.byte_limit, 1);

    let mut paths = vec!["a.md".to_owned(), "Guide.md".to_owned()];
    assert!(native_scan::prioritize(&mut paths, "guide.md#top", "read"));
    assert_eq!(paths, ["Guide.md"]);
}

#[test]
fn the_parse_window_keeps_the_best_and_bounds_its_bytes() {
    let terms = ["lease", "path"];
    let mut window = window::Window::default();
    for n in 0..30 {
        window.offer(n, "a.md", "lease path".into(), "lease path", &terms);
    }
    // Ties keep arrival order, and a later equal one finds no room.
    let kept: Vec<usize> = window.finish().map(|(i, _)| i).collect();
    assert_eq!(kept.len(), window::WINDOW);
    assert_eq!(kept[..3], [0, 1, 2]);

    let mut window = window::Window::default();
    let big = format!("lease path {}", "x".repeat(300 * 1024));
    for n in 0..3 {
        window.offer(n, "a.md", big.clone(), "lease path", &terms);
    }
    assert_eq!(window.finish().count(), 2);

    let many: Vec<String> = (0..20).map(|n| format!("word{n}")).collect();
    assert_eq!(lexical::terms(&many.join(" ")).len(), 16);
    let item = native_fact("a.md", "# The lease table\nbody", "native").item;
    let scan = native_scan::Scan::default();
    assert_eq!(
        lexical::score(&item, "lease tab", &["lease", "tab"], &scan),
        45
    );
}

#[test]
fn a_passed_deadline_reports_the_unvisited_tail_and_missing_history() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.md"), "# A\nbody").unwrap();
    let mut catalog = Catalog::default();
    local::collect(dir.path(), &mut catalog, "body", "why", Instant::now());
    assert!(catalog.incomplete);
    assert!(catalog.scan.history_unavailable);
    assert!(catalog.facts.is_empty());

    let gone = dir.path().join("gone");
    let mut catalog = Catalog::default();
    let end = Instant::now() + Duration::from_secs(2);
    local::collect(&gone, &mut catalog, "body", "why", end);
    assert!(catalog.incomplete);

    let mut catalog = Catalog::default();
    let mut scan = native_scan::Scan::default();
    for _ in 0..4096 {
        catalog.facts.push(plain("x", &[]));
    }
    local::parse(&mut catalog, &mut scan, "a.md", "# A\nbody");
    assert!(scan.item_limit);
    assert_eq!(catalog.facts.len(), 4096);
}
