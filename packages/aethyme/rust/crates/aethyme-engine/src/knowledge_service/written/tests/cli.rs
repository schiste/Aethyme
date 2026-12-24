//! `knowledge ask | approve | reject | apply` as commands: what is recorded on
//! disk, and each refusal that must record nothing.
use super::super::*;
use crate::knowledge_service::test_support::*;
use ledger::Status;

fn name(test: &str) -> String {
    format!("{}::{test}", module_path!())
}

fn call(args: &[&str]) -> Value {
    command(&args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
}

fn statuses(common: &Path) -> Vec<Status> {
    let ledger = ledger::read(common).unwrap();
    ledger.questions.values().map(|q| q.status).collect()
}

fn official(root: &Path, id: &str) -> bool {
    let catalogue = store::load(root).unwrap();
    catalogue.entries[id]
        .resource
        .as_ref()
        .unwrap()
        .authoritative()
}

#[test]
fn asking_answering_and_applying_from_the_checkout() {
    let mut env = ALL.to_vec();
    env.push(("AETHYME_KNOWLEDGE_COMMAND", "/trial/aethyme"));
    if !isolated(
        &name("asking_answering_and_applying_from_the_checkout"),
        &env,
    ) {
        return;
    }
    let (dir, root, ids) = catalogue();
    std::env::set_current_dir(&root).unwrap();
    let common = root.join(".git");
    let id = ids[0].as_str();

    for (args, status) in [
        (&["ask"][..], "invalid"),
        (&["ask", "a", "b", "c", "d"][..], "invalid"),
        (&["ask", "absent"][..], "invalid"),
        (&["ask", ids[1].as_str()][..], "denied"),
        (&["apply", "extra"][..], "invalid"),
        (&["approve"][..], "invalid"),
        (&["approve", "one"][..], "invalid"),
        (&["apply"][..], "approval_required"),
    ] {
        assert_eq!(call(args), error(status), "{args:?}");
    }
    assert!(!ledger::path(&common).exists());
    let unasked = call(&["approve", "1"]);
    assert_eq!(
        (&unasked["ok"], &unasked["status"]),
        (&json!(false), &json!("invalid"))
    );
    assert!(
        unasked["result"]["message"]
            .as_str()
            .unwrap()
            .contains("never asked about")
    );
    assert!(statuses(&common).is_empty());

    let asked = call(&["ask", id, id]);
    assert_eq!(
        asked["result"]["questions"],
        json!([{"number":1,"id":id,"status":"waiting"}])
    );
    let message = asked["result"]["message"].as_str().unwrap();
    assert!(message.contains("**1. Build queue** (NOTES.md)\n\n> Always queue builds\n"));
    assert!(message.contains("! /trial/aethyme knowledge reject 1"));

    let rejected = call(&["reject", "1."]);
    assert_eq!(rejected["ok"], true);
    assert!(
        rejected["result"]["message"]
            .as_str()
            .unwrap()
            .contains("rejected knowledge question(s) 1")
    );
    assert_eq!(statuses(&common), [Status::Rejected]);
    let again = call(&["ask", id]);
    assert_eq!(again["result"]["questions"][0]["status"], "rejected");
    assert!(again["result"]["message"].is_null());
    assert_eq!(call(&["apply"]), error("approval_required"));
    assert!(!official(&root, id));

    let approved = call(&["approve", "1"]);
    assert!(
        approved["result"]["message"]
            .as_str()
            .unwrap()
            .contains("knowledge apply")
    );
    assert_eq!(statuses(&common), [Status::Approved]);

    // The source changed after the approval: nothing is marked.
    write(
        &root,
        "NOTES.md",
        "Never queue builds\n\nNever skip checks\n",
    );
    assert_eq!(call(&["apply"]), error("stale"));
    assert_eq!(call(&["ask", id]), error("stale"));
    assert!(!official(&root, id));
    write(&root, "NOTES.md", NOTES);

    // Another writer holds the catalogue.
    let held = store::writer_lock(&root).unwrap();
    assert_eq!(call(&["apply"]), error("unavailable"));
    drop(held);
    assert!(!official(&root, id));

    let done = call(&["apply"]);
    assert_eq!(done["result"]["approved"], json!([id]));
    assert_eq!(done["result"]["source_changed"], json!([]));
    assert_eq!(
        done["revision"],
        store::load(&root).unwrap().revision.as_str()
    );
    assert!(official(&root, id));
    assert_eq!(call(&["apply"]), error("approval_required"));

    std::env::set_current_dir(dir.path()).unwrap();
    assert_eq!(call(&["apply"]), error("unavailable"));
}

#[test]
fn asking_needs_the_reader_switch_but_answering_does_not() {
    if !isolated(
        &name("asking_needs_the_reader_switch_but_answering_does_not"),
        &[],
    ) {
        return;
    }
    let (_dir, root) = repo(&[]);
    std::env::set_current_dir(&root).unwrap();
    assert_eq!(call(&["ask", "x"]), error("unavailable"));
    assert_eq!(call(&["apply"]), error("unavailable"));
    assert_eq!(call(&["approve", "3"])["status"], "invalid");
}

#[test]
fn an_unreadable_ledger_is_never_overwritten() {
    if !isolated(&name("an_unreadable_ledger_is_never_overwritten"), ALL) {
        return;
    }
    let (_dir, root, ids) = catalogue();
    std::env::set_current_dir(&root).unwrap();
    let common = root.join(".git");
    let file = ledger::path(&common);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "torn").unwrap();
    assert_eq!(call(&["ask", &ids[0]]), error("unavailable"));
    assert_eq!(call(&["apply"]), error("unavailable"));
    let reply = answer(&common, "approve 1").unwrap();
    assert!(reply.contains("could not be saved"), "{reply}");
    assert_eq!(due(&root, &common, &["NOTES.md".into()]), None);
    let base = store::load(&root).unwrap();
    assert_eq!(approved(&common, &base, &base), Err("unavailable"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "torn");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert!(matches!(ledger::read(&common), Err("unavailable")));
}

#[test]
fn only_unasked_current_rules_of_the_changed_files_are_due() {
    if !isolated(
        &name("only_unasked_current_rules_of_the_changed_files_are_due"),
        ALL,
    ) {
        return;
    }
    let (_dir, root) = repo(&[("R.md", "one\ntwo\nthree\nfour\n")]);
    let documents: Vec<Value> = (1..=4)
        .map(|n| {
            json!({"slug":format!("rule{n}"),"kind":"decision","title":"Rule","language":"en","path":"R.md","first":n,"last":n})
        })
        .collect();
    let ids = curate(&root, &json!({"domain":"product","documents":documents}));
    let common = root.join(".git");
    let changed = vec!["R.md".to_owned()];
    assert_eq!(due(&root, &common, &changed).unwrap().len(), 3);
    assert_eq!(due(&root, &common, &[]), Some(Vec::new()));
    let asked = ask::ask(&root, &common, &ids[..2]).unwrap();
    assert_eq!(asked["result"]["questions"][1]["number"], 2);
    let left = due(&root, &common, &changed).unwrap();
    assert_eq!(left.len(), 2);
    assert!(left.iter().all(|id| ids[2..].contains(id)), "{left:?}");
}

#[test]
fn a_long_message_is_never_taken_for_an_answer() {
    let long = format!("approve {}", "1 ".repeat(80));
    assert_eq!(super::super::answer::parse(&long), None);
}

#[test]
fn an_approval_that_policy_blocks_marks_nothing() {
    if !isolated(&name("an_approval_that_policy_blocks_marks_nothing"), ALL) {
        return;
    }
    let (_dir, root, ids) = catalogue();
    std::env::set_current_dir(&root).unwrap();
    let id = ids[0].as_str();
    call(&["ask", id]);
    assert_eq!(call(&["approve", "1"])["ok"], true);
    add_partial_record(&root, &ids[1]);
    let revision = store::load(&root).unwrap().revision;
    let files = catalogue_files(&root);

    assert_eq!(call(&["apply"]), error("blocked"));
    assert_eq!(catalogue_files(&root), files);
    assert_eq!(store::load(&root).unwrap().revision, revision);
    assert!(!official(&root, id));
}
