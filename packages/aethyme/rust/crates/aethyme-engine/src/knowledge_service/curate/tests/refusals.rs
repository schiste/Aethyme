//! Every selection curation must refuse, and why, plus the stdin entry point.
use super::*;
use crate::knowledge_service::test_support as fixtures;
use crate::knowledge_service::test_support::{
    ALL, NOTES, catalogue, commit, is_child, isolated, repo, spawn_in, write,
};

fn name(test: &str) -> String {
    format!("{}::{test}", module_path!())
}

fn try_run(root: &Path, choice: &Value) -> Outcome<Value> {
    let snapshot = store::load(root).unwrap();
    match serde_json::from_value(choice.clone()) {
        Ok(parsed) => run(root, &snapshot, parsed, "preview"),
        Err(_) => Err("unparsed"),
    }
}

/// The base selection with `pointer` set to `value`.
fn with(pointer: &str, value: Value) -> Value {
    let mut choice = fixtures::selection();
    let (parent, key) = pointer.rsplit_once('/').unwrap();
    choice.pointer_mut(parent).unwrap()[key] = value;
    choice
}

#[test]
fn malformed_selections_are_refused_and_write_nothing() {
    if !isolated(
        &name("malformed_selections_are_refused_and_write_nothing"),
        ALL,
    ) {
        return;
    }
    let long = format!("{}\n", "x".repeat(4097));
    let (_dir, root) = repo(&[
        ("NOTES.md", NOTES),
        ("long.md", &long),
        ("control.md", "bell \u{7}\n"),
        ("many.md", &"line\n".repeat(90)),
        ("folder.md/inner.md", "inside a directory\n"),
        ("huge.md", &"y\n".repeat(140_000)),
    ]);
    std::fs::write(root.join("binary.md"), [0xff, 0xfe, b'\n']).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("NOTES.md", root.join("link.md")).unwrap();
    commit(&root, "odd sources");
    assert!(try_run(&root, &fixtures::selection()).is_ok());

    let first = "/documents/0";
    let document = fixtures::selection()["documents"][0].clone();
    let sixty_five: Vec<Value> = (0..65)
        .map(|n| {
            let mut doc = document.clone();
            doc["slug"] = json!(format!("d{n}"));
            doc
        })
        .collect();
    let children = |n: usize| {
        (0..n)
            .map(|n| json!({"slug":format!("s{n}")}))
            .collect::<Vec<_>>()
    };
    let refs: Vec<String> = (0..13).map(|n| format!("r{n}")).collect();
    for (case, choice) in [
        ("no documents", with("/documents", json!([]))),
        ("65 documents", with("/documents", json!(sixty_five))),
        ("same slug", with("/documents/1/slug", json!("queue"))),
        ("bad domain slug", with("/domain", json!("not/ok"))),
        ("17 subdomains", with("/subdomains", json!(children(17)))),
        (
            "same subdomain",
            with("/subdomains", json!([{"slug":"a"},{"slug":"a"}])),
        ),
        (
            "subdomain named as domain",
            with("/subdomains", json!([{"slug":"product"}])),
        ),
        (
            "unknown parent",
            with("/subdomains", json!([{"slug":"a","parent":"absent"}])),
        ),
        (
            "unknown home",
            with(&format!("{first}/home"), json!("absent")),
        ),
        (
            "unknown reference",
            with(&format!("{first}/references"), json!(["absent"])),
        ),
        (
            "self reference",
            with(&format!("{first}/references"), json!(["queue"])),
        ),
        (
            "13 references",
            with(&format!("{first}/references"), json!(refs)),
        ),
        ("blank title", with(&format!("{first}/title"), json!("  "))),
        (
            "long title",
            with(&format!("{first}/title"), json!("t".repeat(181))),
        ),
        (
            "control title",
            with(&format!("{first}/title"), json!("a\nb")),
        ),
        ("no language", with(&format!("{first}/language"), json!(""))),
        (
            "long language",
            with(&format!("{first}/language"), json!("a".repeat(36))),
        ),
        (
            "odd language",
            with(&format!("{first}/language"), json!("en_GB")),
        ),
        (
            "foreign id",
            with(&format!("{first}/id"), json!("requirement_queue_x")),
        ),
        ("line zero", with(&format!("{first}/first"), json!(0))),
        ("backwards", with(&format!("{first}/first"), json!(2))),
        ("past the end", with(&format!("{first}/last"), json!(9))),
        ("blank passage", {
            let mut c = with(&format!("{first}/first"), json!(2));
            c["documents"][0]["last"] = json!(2);
            c
        }),
        ("81 lines", {
            let mut c = with(&format!("{first}/path"), json!("many.md"));
            c["documents"][0]["last"] = json!(81);
            c
        }),
        (
            "4097 bytes",
            with(&format!("{first}/path"), json!("long.md")),
        ),
        (
            "control text",
            with(&format!("{first}/path"), json!("control.md")),
        ),
        (
            "not utf-8",
            with(&format!("{first}/path"), json!("binary.md")),
        ),
        (
            "a directory",
            with(&format!("{first}/path"), json!("folder.md")),
        ),
        (
            "over 256 KiB",
            with(&format!("{first}/path"), json!("huge.md")),
        ),
        (
            "untracked",
            with(&format!("{first}/path"), json!("absent.md")),
        ),
        ("a link", with(&format!("{first}/path"), json!("link.md"))),
    ] {
        assert_eq!(try_run(&root, &choice), Err("invalid"), "{case}");
    }
    assert_eq!(store::load(&root).unwrap().revision, "initial");
    assert!(!root.join(".aethyme/knowledge/manifest.json").exists());
}

#[test]
fn a_changed_policy_or_revision_is_not_published_over() {
    if !isolated(
        &name("a_changed_policy_or_revision_is_not_published_over"),
        ALL,
    ) {
        return;
    }
    let (_dir, root) = repo(&[("NOTES.md", NOTES)]);
    let empty = store::load(&root).unwrap();
    fixtures::curate(&root, &fixtures::selection());
    let published = store::load(&root).unwrap();
    let mut other = fixtures::selection();
    other["domain"] = json!("elsewhere");
    let parsed = serde_json::from_value(other).unwrap();
    assert_eq!(run(&root, &empty, parsed, "preview"), Err("stale"));
    assert_eq!(store::load(&root).unwrap().revision, published.revision);

    // Moving an existing domain under another one changes its policy chain.
    let domain = published
        .entries
        .iter()
        .find(|(_, e)| e.governance.is_some())
        .unwrap()
        .0
        .clone();
    let mut nested = fixtures::selection();
    nested["domain"] = json!("outer");
    nested["subdomains"] = json!([{"slug":"product","id":domain}]);
    assert_eq!(try_run(&root, &nested), Err("denied"));
}

#[test]
fn the_passage_reader_only_vouches_for_a_clean_pinned_source() {
    if !isolated(
        &name("the_passage_reader_only_vouches_for_a_clean_pinned_source"),
        ALL,
    ) {
        return;
    }
    let (_dir, root, ids) = catalogue();
    let entries = store::load(&root).unwrap().entries;
    let entry = &entries[&ids[0]];
    let mut reader = passages::Reader::new(&root);
    assert_eq!(reader.matches(entry), Some(true));
    let mut reworded = entry.clone();
    reworded.resource.as_mut().unwrap().editions[0].body = "other".into();
    // The second look at a path reuses what the first one checked.
    assert_eq!(reader.matches(&reworded), Some(false));
    let mut partial = entry.clone();
    partial.node.partial = true;
    assert_eq!(reader.matches(&partial), None);

    write(&root, "NOTES.md", &format!("{NOTES}uncommitted\n"));
    let mut reader = passages::Reader::new(&root);
    assert_eq!(reader.matches(entry), None);
    assert_eq!(reader.matches(entry), None, "a dirty path stays unknown");

    let outside = tempfile::tempdir().unwrap();
    assert_eq!(passages::Reader::new(outside.path()).matches(entry), None);

    // Sixteen paths is the most one reader checks.
    let mut reader = passages::Reader::new(&root);
    for n in 0..17 {
        let mut other = entry.clone();
        let path = format!("absent-{n}.md");
        other.node.source.as_mut().unwrap().path = path.clone();
        other.resource.as_mut().unwrap().provenance.source = path;
        assert_eq!(reader.matches(&other), None);
    }
    assert_eq!(reader.matches(entry), None);
}

#[test]
fn curate_reads_its_selection_from_stdin() {
    let test = name("curate_reads_its_selection_from_stdin");
    if is_child() {
        let root = std::env::current_dir().unwrap().canonicalize().unwrap();
        let args: Vec<String> =
            serde_json::from_str(&std::env::var("CURATE_ARGS").unwrap()).unwrap();
        let reply = crate::knowledge_service::enrollment::run(&args);
        let got = reply["status"].as_str().unwrap();
        assert_eq!(got, std::env::var("CURATE_STATUS").unwrap(), "{reply}");
        if got == "ok" {
            assert_eq!(reply["result"]["preview"], true);
            assert_eq!(
                reply["result"]["public_excerpts"].as_array().unwrap().len(),
                2
            );
        }
        assert_eq!(store::load(&root).unwrap().revision, "initial");
        return;
    }
    let (_dir, root) = repo(&[("NOTES.md", NOTES)]);
    let good = fixtures::selection().to_string();
    let base = ["curate", "--allow-write"];
    for (rest, stdin, status) in [
        (&["initial", "preview"][..], good.clone(), "ok"),
        (&["initial"][..], good.clone(), "invalid"),
        (&["other", "preview"][..], good.clone(), "stale"),
        (&["initial", "preview"][..], "{".into(), "invalid"),
        (
            &["initial", "preview"][..],
            format!("{good}{}", " ".repeat(65536)),
            "invalid",
        ),
    ] {
        let args = json!([&base[..], rest].concat()).to_string();
        // The child starts where the parent stands, so hand it the checkout.
        let mut env = ALL.to_vec();
        env.extend([("CURATE_ARGS", args.as_str()), ("CURATE_STATUS", status)]);
        spawn_in(&root, &test, &env, stdin.as_bytes());
    }
}
