//! `knowledge publish` end to end: the preview, the confirmation, what lands
//! in the checkout, and every refusal that must leave it untouched.
use super::*;
use crate::knowledge_service::test_support::*;
use std::collections::BTreeSet;

const HERE: &str = module_path!();
const CATALOGUE: &str = ".aethyme/knowledge";
const SELECTION: &str = ".aethyme/knowledge/selection.json";

fn name(test: &str) -> String {
    format!("{HERE}::{test}")
}

/// A checkout with notes and an uncommitted selection, made the current one.
fn fixture() -> (tempfile::TempDir, PathBuf) {
    let (dir, root) = repo(&[("NOTES.md", NOTES)]);
    write(&root, SELECTION, &selection().to_string());
    std::env::set_current_dir(&root).unwrap();
    (dir, root)
}

fn run(args: &[&str]) -> Value {
    let args: Vec<String> = std::iter::once("publish")
        .chain(args.iter().copied())
        .map(str::to_owned)
        .collect();
    command(&args)
}

fn preview(extra: &[&str]) -> Value {
    run(&[&["--allow-write", "--json"], extra].concat())
}

fn confirm(digest: &str) -> Value {
    run(&["--allow-write", "--json", "--confirm", digest])
}

fn digest(reply: &Value) -> String {
    reply["result"]["digest"].as_str().unwrap().to_owned()
}

/// Preview, confirm and commit, so the next preview starts from this catalogue.
fn publish_and_commit(root: &Path, extra: &[&str]) -> Value {
    let shown = preview(extra);
    assert_eq!(shown["status"], "ok", "{shown}");
    let done = confirm(&digest(&shown));
    assert_eq!(done["status"], "ok", "{done}");
    commit(root, "catalogue");
    done
}

fn ids(root: &Path) -> Vec<String> {
    let text = std::fs::read(root.join(SELECTION)).unwrap();
    let value: Value = serde_json::from_slice(&text).unwrap();
    value["documents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap().to_owned())
        .collect()
}

fn previews_dir(root: &Path) -> PathBuf {
    root.join(".git/aethyme/knowledge-publish")
}

fn saved(root: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(previews_dir(root))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect()
}

fn files(root: &Path) -> BTreeSet<String> {
    std::fs::read_dir(root.join(CATALOGUE))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect()
}

fn excerpts(reply: &Value) -> Vec<String> {
    reply["result"]["public_excerpts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["edition"]["body"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn arguments_and_grants_are_checked_before_anything_is_read() {
    if !isolated(
        &name("arguments_and_grants_are_checked_before_anything_is_read"),
        ALL,
    ) {
        return;
    }
    let (_dir, root) = fixture();
    for args in [
        &["--refresh"][..],
        &["--confirm"][..],
        &["--allow-write", "--force"][..],
    ] {
        assert_eq!(run(args), error("invalid"), "{args:?}");
    }
    let refused = run(&["--json"]);
    assert_eq!(refused["status"], "denied");
    assert_eq!(
        refused["detail"],
        "Run with --allow-write, AETHYME_KNOWLEDGE_K6=1 and AETHYME_KNOWLEDGE_K2=1."
    );
    let both = preview(&["--refresh", "x", "--confirm", "y"]);
    assert_eq!(both["status"], "invalid");
    assert_eq!(
        both["detail"],
        "--refresh belongs to the preview; confirm its digest alone."
    );
    assert!(!root.join(".git/aethyme").exists());
}

#[test]
fn the_writer_variable_is_needed_as_well_as_the_flag() {
    if !isolated(
        &name("the_writer_variable_is_needed_as_well_as_the_flag"),
        &[("AETHYME_KNOWLEDGE_K6", "1")],
    ) {
        return;
    }
    let (_dir, root) = fixture();
    assert_eq!(preview(&[])["status"], "denied");
    assert!(!root.join(".git/aethyme").exists());
}

#[test]
fn a_preview_writes_nothing_and_its_confirmation_writes_the_catalogue() {
    if !isolated(
        &name("a_preview_writes_nothing_and_its_confirmation_writes_the_catalogue"),
        ALL,
    ) {
        return;
    }
    let (_dir, root) = fixture();
    let head = git(&root, &["rev-parse", "HEAD"]);
    let input = std::fs::read(root.join(SELECTION)).unwrap();

    let text = run(&["--allow-write"]);
    let shown = text["result"]["text"].as_str().unwrap();
    let token = digest(&text);
    assert!(shown.starts_with(&format!(
        "Preview, nothing written. Quoted from commit {head}."
    )));
    assert!(shown.contains("  | Always queue builds") && shown.contains("lines 1-1"));
    assert!(shown.contains("Unchanged passages: 0."));
    assert!(shown.contains(&format!("--confirm {token}")));
    assert_eq!(text["result"]["preview"], true);
    assert_eq!(text["result"]["commit"], head);
    assert_eq!(text["revision"], "initial");
    assert!(text["result"].get("candidate_revision").is_none());
    assert_eq!(files(&root), ["selection.json".to_owned()].into());
    assert_eq!(std::fs::read(root.join(SELECTION)).unwrap(), input);
    assert_eq!(
        saved(&root),
        [previews_dir(&root).join(format!("{token}.json"))]
    );

    // A preview of the same inputs allocates new IDs, so this one is separate.
    let done = run(&["--allow-write", "--confirm", &token]);
    assert_eq!(done["status"], "ok", "{done}");
    assert_eq!(done["result"]["preview"], false);
    assert!(done["result"].get("candidate_revision").is_none());
    let report = done["result"]["text"].as_str().unwrap();
    assert!(report.starts_with("Published. Quoted from commit"));
    assert!(report.contains("git add -f .aethyme/knowledge"));
    assert_eq!(done["result"]["unreferenced_shards"], 0);
    let catalogue = store::load(&root).unwrap();
    assert_eq!(done["revision"], catalogue.revision.as_str());
    assert_eq!(
        store::digest(&std::fs::read(root.join(CATALOGUE).join("manifest.json")).unwrap()),
        catalogue.revision
    );
    for id in ids(&root) {
        assert!(catalogue.entries.contains_key(&id), "{id}");
    }
    assert!(saved(&root).is_empty());
    assert_eq!(confirm(&token)["status"], "stale");

    // Uncommitted, the catalogue here differs from the commit's.
    let early = preview(&[]);
    assert_eq!(early["status"], "stale");
    assert!(early["detail"].as_str().unwrap().contains("git add -f"));
    commit(&root, "catalogue");
    let again = preview(&[]);
    assert_eq!(again["status"], "unchanged");
    assert_eq!(
        again["detail"],
        "Every selected passage already matches the catalogue."
    );
    assert_eq!(store::load(&root).unwrap().revision, catalogue.revision);
}

#[test]
fn moved_passages_follow_and_changed_ones_wait_for_refresh() {
    if !isolated(
        &name("moved_passages_follow_and_changed_ones_wait_for_refresh"),
        ALL,
    ) {
        return;
    }
    let (_dir, root) = fixture();
    publish_and_commit(&root, &[]);
    let ids = ids(&root);

    write(&root, "NOTES.md", &format!("# Rules\n{NOTES}"));
    commit(&root, "heading");
    crate::phase_spans::take();
    let done = publish_and_commit(&root, &[]);
    let reads = crate::phase_spans::take();
    let reads = reads.iter().filter(|(n, _)| *n == "knowledge_source_read");
    // Both records quote one file: read once to preview, once to confirm.
    assert_eq!(reads.count(), 2);
    let moved = done["result"]["moved"].as_array().unwrap();
    assert_eq!(
        moved[0],
        json!({"id":ids[0],"path":"NOTES.md","was":[1,1],"now":[2,2]})
    );
    assert_eq!(moved[1]["now"], json!([4, 4]));
    let source = |id: &str| {
        let entry = &store::load(&root).unwrap().entries[id];
        entry.node.source.clone().unwrap()
    };
    assert_eq!(
        (source(&ids[0]).start_line, source(&ids[1]).start_line),
        (2, 4)
    );

    // One passage changes and the other moves in the same commit.
    write(
        &root,
        "NOTES.md",
        "# Rules\nSometimes queue builds\n\n\nNever skip checks\n",
    );
    commit(&root, "change");
    let before = store::load(&root).unwrap().revision;
    let text = run(&["--allow-write"]);
    assert_eq!(text["status"], "ok", "{text}");
    let held = &text["result"]["needs_decision"][0];
    assert_eq!(held["id"], ids[0]);
    assert_eq!(held["why"], "changed");
    assert_eq!(held["old"], "Always queue builds");
    assert_eq!(held["new"], "Sometimes queue builds");
    let shown = text["result"]["text"].as_str().unwrap();
    assert!(shown.contains(&format!(
        "Changed, needs a decision (left as published): {}",
        ids[0]
    )));
    assert!(shown.contains("  published:\n  | Always queue builds"));
    assert!(shown.contains("  now:\n  | Sometimes queue builds"));
    assert!(shown.contains(&format!("preview with `--refresh {}`", ids[0])));
    assert!(shown.contains("lines 5-5, was 4-4."));
    publish_and_commit(&root, &[]);
    let body = |id: &str| {
        let entry = &store::load(&root).unwrap().entries[id];
        entry.resource.as_ref().unwrap().editions[0].body.clone()
    };
    assert_eq!(body(&ids[0]), "Always queue builds");
    assert_eq!(source(&ids[1]).start_line, 5);
    assert_ne!(store::load(&root).unwrap().revision, before);

    // Only the held record is left, so there is nothing to confirm.
    let waiting = run(&["--allow-write"]);
    assert_eq!(waiting["status"], "unchanged", "{waiting}");
    assert_eq!(waiting["ok"], true);
    assert!(waiting["result"]["digest"].is_null());
    let shown = waiting["result"]["text"].as_str().unwrap();
    assert!(shown.ends_with("Nothing to publish until a record above is refreshed."));
    assert!(saved(&root).is_empty());

    for unknown in ["requirement_absent_0000000000", ""] {
        let refused = preview(&["--refresh", unknown]);
        assert_eq!(refused["status"], "invalid", "{refused}");
        assert_eq!(
            refused["detail"],
            "--refresh names an id that is not a published record in the selection."
        );
    }
    let done = publish_and_commit(&root, &["--refresh", &ids[0]]);
    assert!(excerpts(&done).contains(&"Sometimes queue builds".to_owned()));
    assert_eq!(body(&ids[0]), "Sometimes queue builds");
    // The shard each publish replaced stays, and the report counts it.
    let left = done["result"]["unreferenced_shards"].as_u64().unwrap();
    assert!(left > 0);
    assert!(render::text(&done["result"]).contains(&format!(
        "{left} older shard files are no longer named by the manifest"
    )));
}

#[test]
fn a_repeated_or_vanished_passage_is_held_not_requoted() {
    if !isolated(
        &name("a_repeated_or_vanished_passage_is_held_not_requoted"),
        ALL,
    ) {
        return;
    }
    let (_dir, root) = fixture();
    publish_and_commit(&root, &[]);
    write(
        &root,
        "NOTES.md",
        "x\nAlways queue builds\ny\nAlways queue builds\nNever skip checks\n",
    );
    commit(&root, "copies");
    let shown = preview(&[]);
    assert_eq!(
        shown["result"]["needs_decision"][0]["why"],
        "found more than once"
    );

    git(&root, &["rm", "-q", "NOTES.md"]);
    commit(&root, "gone");
    let shown = preview(&[]);
    assert_eq!(shown["status"], "unchanged", "{shown}");
    let held = shown["result"]["needs_decision"].as_array().unwrap();
    assert_eq!(held.len(), 2);
    assert_eq!(held[0]["why"], "changed");
    assert!(held[0]["new"].is_null());
}

#[test]
fn approval_follows_a_move_and_is_never_replaced_by_publish() {
    if !isolated(
        &name("approval_follows_a_move_and_is_never_replaced_by_publish"),
        ALL,
    ) {
        return;
    }
    let (_dir, root) = fixture();
    publish_and_commit(&root, &[]);
    let id = ids(&root)[0].clone();
    let revision = store::load(&root).unwrap().revision;
    store::approve(&root, &revision, &[id.clone()].into()).unwrap();
    commit(&root, "approve");
    let official = || {
        let catalogue = store::load(&root).unwrap();
        catalogue.entries[&id]
            .resource
            .as_ref()
            .unwrap()
            .authoritative()
    };
    assert!(official());

    write(&root, "NOTES.md", &format!("# Rules\n{NOTES}"));
    commit(&root, "heading");
    publish_and_commit(&root, &[]);
    assert!(official());

    write(
        &root,
        "NOTES.md",
        "# Rules\nNever queue builds\n\nNever skip checks\n",
    );
    commit(&root, "reverse");
    let before = store::load(&root).unwrap().revision;
    let refused = preview(&["--refresh", &id]);
    assert_eq!(refused["status"], "blocked", "{refused}");
    assert!(
        refused["detail"]
            .as_str()
            .unwrap()
            .contains("approved record")
    );
    assert_eq!(store::load(&root).unwrap().revision, before);
    assert!(official());
}

#[test]
fn a_confirmation_is_bound_to_exactly_what_was_previewed() {
    if !isolated(
        &name("a_confirmation_is_bound_to_exactly_what_was_previewed"),
        ALL,
    ) {
        return;
    }
    let (_dir, root) = fixture();
    let token = digest(&preview(&[]));
    let file = previews_dir(&root).join(format!("{token}.json"));
    let honest = std::fs::read_to_string(&file).unwrap();
    let stale = |reply: Value| {
        assert_eq!(reply["status"], "stale", "{reply}");
        assert!(reply["detail"].as_str().unwrap().contains("Preview again"));
        assert!(!root.join(CATALOGUE).join("manifest.json").exists());
    };
    // Not a digest, and a digest nothing was saved under.
    stale(confirm("../selection"));
    stale(confirm(&"0".repeat(32)));
    for forged in [
        "not json".to_owned(),
        "{}".to_owned(),
        honest.replace("Build queue", "Build stall"),
    ] {
        std::fs::write(&file, forged).unwrap();
        stale(confirm(&token));
    }
    // The right bytes behind a link are still not a saved preview.
    let elsewhere = root.join(".git/elsewhere");
    std::fs::write(&elsewhere, &honest).unwrap();
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &file).unwrap();
    stale(confirm(&token));
    std::fs::remove_file(&file).unwrap();
    std::fs::write(&file, &honest).unwrap();

    let edited = std::fs::read_to_string(root.join(SELECTION)).unwrap();
    write(&root, SELECTION, &format!("{edited}\n"));
    stale(confirm(&token));
    write(&root, SELECTION, &edited);

    // A digest that is consistent but names another candidate.
    let pending = pending::Pending::read(&root).unwrap();
    let mut kept: Value = serde_json::from_str(&honest).unwrap();
    let chosen = kept["kept"]["selection"].take();
    let result =
        json!({"selection":chosen,"candidate_revision":"another","moved":[],"needs_decision":[]});
    let other = pending
        .save(&previews_dir(&root), "initial", &result)
        .unwrap();
    let reply = confirm(&other);
    assert_eq!(reply["detail"], "The candidate changed. Preview again.");
    stale(reply);
    // The honest preview still works after all of that.
    assert_eq!(confirm(&token)["status"], "ok");
}

#[test]
fn an_unusable_selection_or_checkout_is_refused() {
    if !isolated(&name("an_unusable_selection_or_checkout_is_refused"), ALL) {
        return;
    }
    let (dir, root) = fixture();
    let refuses = |status: &str, part: &str| {
        let reply = preview(&[]);
        assert_eq!(reply["status"], status, "{part}: {reply}");
        let detail = reply["detail"].as_str().unwrap();
        assert!(detail.contains(part), "{part}: {detail}");
    };
    let file = root.join(SELECTION);
    std::fs::write(&file, "{").unwrap();
    refuses("invalid", "selection.json first");
    std::fs::write(&file, " ".repeat(65537)).unwrap();
    refuses("invalid", "selection.json first");
    std::fs::remove_file(&file).unwrap();
    refuses("invalid", "selection.json first");
    std::os::unix::fs::symlink(root.join("NOTES.md"), &file).unwrap();
    refuses("invalid", "selection.json first");
    std::fs::remove_file(&file).unwrap();
    std::fs::write(&file, "{}").unwrap();
    refuses("invalid", "`documents` list");
    let mut bad = selection();
    bad["documents"][0]["last"] = json!(40);
    std::fs::write(&file, bad.to_string()).unwrap();
    refuses("invalid", "Curation refused the selection");
    let mut unknown = selection();
    unknown["surprise"] = json!(true);
    std::fs::write(&file, unknown.to_string()).unwrap();
    refuses("invalid", "Curation refused the selection");

    let empty = dir.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    git(&empty, &["init", "-q"]);
    write(&empty, SELECTION, &selection().to_string());
    std::env::set_current_dir(&empty).unwrap();
    refuses("unavailable", "no commit yet");

    let outside = dir.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::env::set_current_dir(&outside).unwrap();
    refuses("unavailable", "inside a Git checkout");

    std::env::set_current_dir(&root).unwrap();
    aethyme_graph_storage::mark_broker_managed_graph(&root.join(".git")).unwrap();
    refuses("denied", "broker-managed main checkout");
    assert!(!root.join(CATALOGUE).join("manifest.json").exists());
}

#[test]
fn the_preview_directory_must_be_a_real_directory_and_old_previews_go() {
    if !isolated(
        &name("the_preview_directory_must_be_a_real_directory_and_old_previews_go"),
        ALL,
    ) {
        return;
    }
    let (dir, root) = fixture();
    let private = root.join(".git/aethyme");
    let refused = |part: &str| {
        let reply = preview(&[]);
        assert_eq!(reply["status"], "denied", "{reply}");
        assert!(reply["detail"].as_str().unwrap().contains(part));
    };
    std::fs::write(&private, "").unwrap();
    refused("a link or a file");
    std::fs::remove_file(&private).unwrap();
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &private).unwrap();
    refused("a link or a file");
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
    std::fs::remove_file(&private).unwrap();

    std::fs::create_dir_all(previews_dir(&root)).unwrap();
    let (old, fresh) = (
        previews_dir(&root).join("old.json"),
        previews_dir(&root).join("fresh.json"),
    );
    for file in [&old, &fresh] {
        std::fs::write(file, "{}").unwrap();
    }
    let past = std::time::SystemTime::now() - std::time::Duration::from_secs(25 * 60 * 60);
    std::fs::File::open(&old)
        .unwrap()
        .set_modified(past)
        .unwrap();
    assert_eq!(preview(&[])["status"], "ok");
    assert!(!old.exists());
    assert!(fresh.exists());
}

#[test]
fn the_installed_scratch_directory_holds_the_clone_and_must_be_safe() {
    if !isolated(
        &name("the_installed_scratch_directory_holds_the_clone_and_must_be_safe"),
        ALL,
    ) {
        return;
    }
    // The first install wins, so one place is rearranged between runs.
    fn scratch(root: &Path) -> Option<PathBuf> {
        Some(root.parent()?.join("scratch"))
    }
    install(scratch);
    let (dir, root) = fixture();
    let place = dir.path().canonicalize().unwrap().join("scratch");
    let refused = |status: &str, part: &str| {
        let reply = preview(&[]);
        assert_eq!(reply["status"], status, "{reply}");
        assert!(reply["detail"].as_str().unwrap().contains(part), "{reply}");
    };
    refused("unavailable", "could not be created");
    std::fs::write(&place, "").unwrap();
    refused("denied", "a link or a file");
    std::fs::remove_file(&place).unwrap();
    std::os::unix::fs::symlink(&root, &place).unwrap();
    refused("denied", "a link or a file");
    std::fs::remove_file(&place).unwrap();
    std::fs::create_dir_all(&place).unwrap();
    assert_eq!(preview(&[])["status"], "ok");
    // The clone is removed on the way out.
    assert_eq!(std::fs::read_dir(&place).unwrap().count(), 0);

    // Inside a broker-managed repository no isolated clone can be made.
    git(&place, &["init", "-q"]);
    aethyme_graph_storage::mark_broker_managed_graph(&place.join(".git")).unwrap();
    refused("denied", "inside a managed repository");
    assert!(!root.join(CATALOGUE).join("manifest.json").exists());
}

#[test]
fn a_preview_that_cannot_be_stored_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let pending = pending::Pending {
        input: b"{}".to_vec(),
        selection: json!({}),
        head: "head".into(),
    };
    let result = json!({"candidate_revision":"c","selection":{},"moved":[],"needs_decision":[]});
    assert_eq!(
        pending.save(&dir.path().join("absent"), "base", &result),
        Err((
            "unavailable",
            "The preview could not be saved in the Git directory."
        ))
    );
}

#[test]
fn a_document_the_catalogue_does_not_hold_is_left_as_written() {
    let written = json!({"documents":[
        {"slug":"a","path":"a.md","first":1,"last":1},
        {"id":"requirement_new_AAAAAAAAAA","slug":"b","path":"b.md","first":1,"last":1}]});
    let mut selection = written.clone();
    let report = drift::follow(
        Path::new("/missing"),
        &store::Snapshot::default(),
        "head",
        &mut selection,
        &BTreeSet::new(),
        &mut Default::default(),
    )
    .unwrap();
    assert_eq!(selection, written);
    assert_eq!(report, json!({"moved":[],"needs_decision":[]}));
}

#[cfg(unix)]
#[test]
fn storage_that_refuses_writes_leaves_the_catalogue_untouched() {
    if !isolated(
        &name("storage_that_refuses_writes_leaves_the_catalogue_untouched"),
        ALL,
    ) {
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let (_dir, root) = fixture();
    mode(&root.join(".git"), 0o500);
    let refused = previews::directory(&root);
    mode(&root.join(".git"), 0o700);
    assert!(refused.is_err(), "{refused:?}");

    publish_and_commit(&root, &[]);
    write(&root, "NOTES.md", &format!("Intro\n\n{NOTES}"));
    commit(&root, "move passages");
    let shown = preview(&[]);
    let catalogue = root.join(CATALOGUE);
    let before = std::fs::read(catalogue.join("manifest.json")).unwrap();
    mode(&catalogue, 0o500);
    let done = confirm(&digest(&shown));
    mode(&catalogue, 0o700);
    assert_eq!(done["status"], "unavailable", "{done}");
    assert_eq!(
        std::fs::read(catalogue.join("manifest.json")).unwrap(),
        before
    );
}
