//! Queries against real checkouts: the native scan, the document index, the
//! batch, grants, exports, replay and obligations.
use super::super::*;
use crate::knowledge_service::test_support::*;
use aethyme_graph_schema::knowledge::Visibility;

fn name(test: &str) -> String {
    format!("{}::{test}", module_path!())
}

const DOCS: &[(&str, &str)] = &[
    (
        "docs/guides/filters.md",
        "# Replacing filters\nsee below.\n\n## Water carbon\nWhen the flow drops, swap the cartridge: this is how filters replacing works for the carbon water line. Close the valve first, drain the housing, seat the new cartridge and run two litres through before use.\n",
    ),
    (
        "docs/tests/filters.md",
        "# Replacing filters\nfixture copy of the filters page about water carbon replacing.\n",
    ),
    (
        "docs/setup.md",
        "# Device\n\n## Setup\nplug the thermostat in\n\n## Setup\ncalibrate the thermostat sensor\n",
    ),
    (
        "docs/archive/old.md",
        "---\nstatus: archived\n---\n# Old thermostat\nthermostat battery notes from before\n",
    ),
];

fn paths(out: &Value) -> Vec<String> {
    out["citations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["path"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn native_search_reads_files_and_history_without_an_index() {
    if !isolated(
        &name("native_search_reads_files_and_history_without_an_index"),
        ALL,
    ) {
        return;
    }
    let (dir, root) = repo(DOCS);
    commit(
        &root,
        "keep filters\n\nDecision:\nkeep the almandine cartridge\n",
    );
    let search = run(&root, "filters replacing", "search", 8, true).unwrap();
    assert!(
        paths(&search).contains(&"docs/guides/filters.md".to_owned()),
        "{search}"
    );
    assert!(search["discovery"]["by_kind"].is_object());
    assert_eq!(search["observability"]["cache"], "none");
    assert_eq!(
        search["observability"]["native_scan"]["history_unavailable"],
        false
    );
    assert!(search["observability"]["commits"].as_u64().unwrap() >= 1);
    let decided = run(&root, "almandine", "search", 8, true).unwrap();
    assert!(paths(&decided)[0].starts_with("commit:"), "{decided}");
    assert_eq!(decided["citations"][0]["status"], "archived");
    // An exact path is read alone, without history.
    let read = run(&root, "docs/setup.md", "read", 8, true).unwrap();
    assert_eq!(read["observability"]["native_scan"]["exact_path"], true);
    assert_eq!(read["observability"]["commits"], 0);
    assert!(paths(&read).iter().all(|p| p == "docs/setup.md"), "{read}");
    let why = run(&root, "thermostat", "why", 8, true).unwrap();
    assert!(!paths(&why).is_empty());
    let remote = query(&root, "thermostat", "search", 8).unwrap();
    assert!(paths(&remote).is_empty(), "native files stay local");

    let plain = dir.path().join("plain");
    write(&plain, "notes.md", "# Thermostat\nbattery");
    let walked = run(&plain, "battery", "search", 8, true).unwrap();
    assert_eq!(paths(&walked), ["notes.md"]);
    assert_eq!(
        walked["observability"]["native_scan"]["history_unavailable"],
        true
    );

    for (request, operation, limit) in [
        (" ", "search", 1),
        ("q", "delete", 1),
        ("q", "search", 0),
        ("q", "search", 33),
        (&"q".repeat(2049), "search", 1),
    ] {
        assert_eq!(
            run(&root, request, operation, limit, false),
            Err("invalid knowledge query".into())
        );
    }
    let drift = run(&root, "*", "drift", 8, true).unwrap();
    assert_eq!(drift["edits"], 0);
    assert_eq!(
        run_pinned(&root, "q", "search", 1, false, Some("other")),
        Ok(None)
    );
}

#[test]
fn reads_are_refused_while_the_reader_switch_is_off() {
    if !isolated(
        &name("reads_are_refused_while_the_reader_switch_is_off"),
        &[],
    ) {
        return;
    }
    let root = std::path::Path::new("/missing");
    assert_eq!(
        query(root, "q", "search", 1),
        Err("knowledge unavailable".into())
    );
    assert!(replay::compare(root, "r", "q").is_err());
    assert_eq!(
        collections::export(root, "r", &["a".to_owned()].into()),
        Err("unavailable")
    );
    assert_eq!(collections::resolve(&[], "a::b", 1), Err("unavailable"));
    assert_eq!(maintenance::review(root, &[], None), Err("unavailable"));
    assert!(search_batch(root, "[\"a\"]", 1, true).is_err());
}

fn index_env<'a>(mode: &'a str, cache: &'a str) -> Vec<(&'a str, &'a str)> {
    let mut env = ALL.to_vec();
    env.push(("AETHYME_KNOWLEDGE_K4_INDEX", mode));
    env.push(("AETHYME_HOST_CACHE_DIR", cache));
    env
}

#[test]
fn indexed_search_reuses_postings_and_prefers_guides() {
    let cache = tempfile::tempdir().unwrap();
    let cache = cache.path().canonicalize().unwrap();
    if !isolated(
        &name("indexed_search_reuses_postings_and_prefers_guides"),
        &index_env("1", cache.to_str().unwrap()),
    ) {
        return;
    }
    let (_dir, root) = repo(DOCS);
    let search = |q: &str| run(&root, q, "search", 8, true).unwrap();
    let first = search("filters replacing");
    assert_eq!(first["observability"]["cache"], "documents_v1", "{first}");
    assert_eq!(first["observability"]["document_index"]["built"], 4);
    let found = paths(&first);
    assert_eq!(found[0], "docs/guides/filters.md", "{first}");
    let again = search("filters replacing");
    assert_eq!(again["observability"]["document_index"]["reused"], 4);
    assert_eq!(paths(&again), found);
    // A heading that repeats needs the whole file to keep its anchor.
    let setup = search("calibrate thermostat sensor");
    let row = setup["citations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["path"] == "docs/setup.md")
        .unwrap();
    assert_eq!(row["start_line"], 6, "{setup}");
    let old = search("thermostat battery notes");
    assert!(paths(&old).contains(&"docs/archive/old.md".to_owned()));
    assert_eq!(paths(&search("?")), Vec::<String>::new());

    let asked = json!(["filters replacing", "thermostat"]).to_string();
    let batch = search_batch(&root, &asked, 3, true).unwrap();
    assert_eq!(
        (&batch["requested"], &batch["completed"]),
        (&json!(2), &json!(2))
    );
    assert_eq!(
        batch["results"][0]["citations"][0]["path"],
        "docs/guides/filters.md"
    );
    assert_eq!(batch["observability"]["cache"], "documents_v1");
    let brief = brief_search(&batch);
    assert_eq!(brief["completed"], 2);
    assert_eq!(brief_search(&first)["completed"], 1);
    assert!(search_batch(&root, &asked, 3, false).is_err());
    assert!(search_batch(&root, "[]", 3, true).is_err());

    // Without any document there is nothing to index.
    let (_empty, bare) = repo(&[("main.rs", "fn main() {}\n")]);
    let fallback = run(&bare, "main", "search", 8, true).unwrap();
    assert_eq!(fallback["observability"]["cache"], "fallback");
    assert_eq!(
        search_batch(&bare, &asked, 3, true),
        Err("document index unavailable".into())
    );
}

#[test]
fn a_tracked_only_index_never_falls_back_to_untracked_files() {
    let cache = tempfile::tempdir().unwrap();
    let cache = cache.path().canonicalize().unwrap();
    if !isolated(
        &name("a_tracked_only_index_never_falls_back_to_untracked_files"),
        &index_env("tracked", cache.to_str().unwrap()),
    ) {
        return;
    }
    let (_dir, root) = repo(&[]);
    write(&root, "loose.md", "# Loose\nalmandine\n");
    let out = run(&root, "almandine", "search", 8, true).unwrap();
    assert_eq!(out["observability"]["cache"], "unavailable", "{out}");
    assert_eq!(
        out["observability"]["native_scan"]["listing_incomplete"],
        true
    );
    assert_eq!(out["observability"]["incomplete"], true);
    assert!(paths(&out).is_empty());
}

#[test]
fn grants_exports_and_replay_are_pinned_to_one_revision() {
    if !isolated(
        &name("grants_exports_and_replay_are_pinned_to_one_revision"),
        ALL,
    ) {
        return;
    }
    use collections::{Grant, Source, resolve};
    let (_dir, root, ids) = catalogue();
    let snapshot = store::load(&root).unwrap();
    let revision = snapshot.revision.as_str();
    let id = ids[0].as_str();
    let term = format!("team::{id}");
    let grant = |source: Source| {
        let grants = [Grant {
            namespace: "team",
            revision,
            source,
        }];
        resolve(&grants, &term, 4)
    };
    for source in [
        Source::Public(&root),
        Source::Companion(&root, Visibility::Internal),
        Source::Local(&root, Visibility::Private),
        Source::Ephemeral(&snapshot, Visibility::Public),
    ] {
        let out = grant(source).unwrap();
        assert_eq!(out["citations"][0]["id"], id);
        assert_eq!(out["namespace"], "team");
        assert_eq!(out["revision"], revision);
    }
    let other = |source: Source, revision: &str| {
        let grants = [Grant {
            namespace: "team",
            revision,
            source,
        }];
        resolve(&grants, &term, 4)
    };
    assert_eq!(other(Source::Public(&root), "old"), Err("unavailable"));
    assert_eq!(
        other(Source::Local(&root, Visibility::Public), "old"),
        Err("unavailable")
    );
    assert_eq!(
        other(Source::Ephemeral(&snapshot, Visibility::Public), "old"),
        Err("unavailable")
    );
    let twice = [0, 1].map(|_| Grant {
        namespace: "team",
        revision,
        source: Source::Public(&root),
    });
    assert_eq!(resolve(&twice, &term, 4), Err("unavailable"));
    assert_eq!(resolve(&twice, "none::x", 4), Err("unavailable"));
    for (term, limit) in [
        ("plain", 4),
        ("::x", 4),
        ("team:: ", 4),
        ("team::x", 0),
        ("team::x", 17),
    ] {
        assert_eq!(resolve(&twice, term, limit), Err("invalid"), "{term}");
    }

    let chosen = ids.iter().cloned().collect();
    let bundle = collections::export(&root, revision, &chosen).unwrap();
    assert_eq!(bundle["manifest"]["sources"].as_array().unwrap().len(), 2);
    assert_eq!(collections::verify_export(&root, &bundle), Ok(()));
    let mut tampered = bundle.clone();
    tampered["manifest"]["sources"][0]["title"] = json!("other");
    assert_eq!(collections::verify_export(&root, &tampered), Err("stale"));
    for (pointer, value) in [
        ("/manifest/revision", json!(1)),
        ("/manifest/sources", json!(1)),
    ] {
        let mut bad = bundle.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        assert_eq!(collections::verify_export(&root, &bad), Err("invalid"));
    }
    assert_eq!(
        collections::export(&root, "old", &chosen),
        Err("unavailable")
    );
    assert_eq!(
        collections::export(&root, revision, &BTreeSet::new()),
        Err("invalid")
    );
    let many = (0..17).map(|n| n.to_string()).collect();
    assert_eq!(collections::export(&root, revision, &many), Err("invalid"));

    let replayed = replay::compare(&root, revision, "queue checks").unwrap();
    assert_eq!(replayed["revision"], revision);
    assert_eq!(replayed["visible"].as_array().unwrap().len(), 2);
    assert_eq!(replayed["visible"][0][0], "NOTES.md");
    for arm in ["control", "experiment"] {
        assert!(
            !replayed[arm]["shown"].as_array().unwrap().is_empty(),
            "{arm}"
        );
        assert!(!replayed[arm]["candidates"].as_array().unwrap().is_empty());
    }
    assert_eq!(
        replay::compare(&root, "old", "q"),
        Err("stale snapshot".into())
    );
    for (revision, request) in [("", "q"), (revision, " ")] {
        assert_eq!(
            replay::compare(&root, revision, request),
            Err("invalid replay request".into())
        );
    }
}

#[test]
fn checkout_review_separates_unchanged_changed_and_unknown_passages() {
    if !isolated(
        &name("checkout_review_separates_unchanged_changed_and_unknown_passages"),
        ALL,
    ) {
        return;
    }
    let (_dir, root, ids) = catalogue();
    let changed = ["NOTES.md".to_owned()];
    let review = || maintenance::review_checkout(&root, &changed).unwrap();
    let clean = review();
    assert_eq!(
        clean["passages"],
        json!({"checked":2,"unchanged":2,"unknown":0})
    );
    assert_eq!(clean["pending"], 0);

    write(
        &root,
        "NOTES.md",
        "Sometimes queue builds\n\nNever skip checks\n",
    );
    let dirty = review();
    assert_eq!(
        dirty["passages"],
        json!({"checked":0,"unchanged":0,"unknown":2})
    );
    assert_eq!(dirty["pending"], 2);
    commit(&root, "change");
    let after = review();
    assert_eq!(
        after["passages"],
        json!({"checked":2,"unchanged":1,"unknown":0})
    );
    let preview = &after["refresh_previews"][0];
    assert_eq!(preview["documents"][0]["path"], "NOTES.md", "{after}");
    assert!(
        preview["documents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == ids[0])
    );
}

#[test]
fn native_history_and_parsing_stay_within_their_bounds() {
    if !isolated(
        &name("native_history_and_parsing_stay_within_their_bounds"),
        ALL,
    ) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    git(&root, &["init", "-q"]);
    write(&root, "a.md", "# Almandine\nbody\n");
    let search = || run(&root, "almandine", "search", 8, true).unwrap();
    let unborn = search();
    assert_eq!(
        unborn["observability"]["native_scan"]["history_unavailable"],
        true
    );
    assert_eq!(unborn["observability"]["incomplete"], true);

    // More sections than are kept, in one commit message and then in documents.
    let message = root.join("message");
    std::fs::write(&message, format!("big\n\n{}", "Problem:\nx\n".repeat(4200))).unwrap();
    git(&root, &["add", "a.md"]);
    git(&root, &["commit", "-q", "-F", message.to_str().unwrap()]);
    std::fs::remove_file(&message).unwrap();
    let crowded = search();
    assert_eq!(crowded["observability"]["native_scan"]["item_limit"], true);
    assert_eq!(crowded["observability"]["samples"], 4096);
    for file in ["b.md", "c.md"] {
        write(&root, file, &"# h\nx\n".repeat(4200));
    }
    let full = search();
    assert_eq!(full["observability"]["native_scan"]["item_limit"], true);
    assert_eq!(full["observability"]["samples"], 4096);

    // A log larger than is read counts as no history.
    let long = format!("huge\n\n{}", "almandine\n".repeat(60_000));
    std::fs::write(&message, long).unwrap();
    git(
        &root,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-F",
            message.to_str().unwrap(),
        ],
    );
    let huge = search();
    assert_eq!(
        huge["observability"]["native_scan"]["history_unavailable"],
        true
    );
    assert_eq!(huge["observability"]["commits"], 0);
}

/// A document is cited once in the first places; the section that answers is
/// often its other one.
#[test]
fn a_search_names_the_next_best_section_of_a_cited_document() {
    if !isolated(
        &name("a_search_names_the_next_best_section_of_a_cited_document"),
        ALL,
    ) {
        return;
    }
    let page = "# Pump\n\nThe pump filter is a pump filter: clean the pump filter, then seat the pump filter again and check the pump filter housing for wear before the pump runs.\n\n## Storage\n\nKeep the box dry.\n\n## Warranty\n\nThe filter of the pump is covered for two years.\n";
    let (_dir, root) = repo(&[
        ("docs/pump.md", page),
        ("docs/lamp.md", "# Lamp\n\nA pump has no filter lamp.\n"),
    ]);
    let search = run(&root, "pump filter", "search", 5, true).unwrap();
    let row = |path: &str| {
        let rows = search["citations"].as_array().unwrap();
        rows.iter().find(|row| row["path"] == path).unwrap().clone()
    };
    let pump = row("docs/pump.md");
    let spans = [
        pump["start_line"].as_u64().unwrap(),
        pump["also"]["start_line"].as_u64().unwrap(),
    ];
    assert!(spans.contains(&1) && spans.contains(&9), "{search}");
    // One section is all this page has.
    assert!(row("docs/lamp.md").get("also").is_none(), "{search}");
}
