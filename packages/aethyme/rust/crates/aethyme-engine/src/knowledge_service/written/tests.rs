use super::*;
use std::process::Command;
mod cli;

fn git(root: &Path, args: &[&str]) {
    let identity = ["user.name=Tester", "user.email=test@example.invalid"];
    let output = Command::new("git")
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .args(["-c", identity[0], "-c", identity[1]])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn only_a_message_that_is_just_an_answer_counts() {
    use ledger::Status::{Approved, Rejected};
    let some = |status, numbers: &[u64]| Some((status, numbers.iter().copied().collect()));
    assert_eq!(
        answer::parse(" Approve 12, 13 and 14. "),
        some(Approved, &[12, 13, 14])
    );
    assert_eq!(answer::parse("reject 2"), some(Rejected, &[2]));
    for other in [
        "approve",
        "yes",
        "please approve 12",
        "approve 12 but fix the title",
        "approve all",
        "approve 1-3",
        "> approve 12",
        "<task-notification>approve 12</task-notification>",
    ] {
        assert_eq!(answer::parse(other), None, "{other}");
    }
}

#[test]
fn typed_approval_works_in_a_managed_session_worktree() {
    if std::env::var_os("AETHYME_WRITTEN_TEST").is_none() {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "knowledge_service::written::tests::typed_approval_works_in_a_managed_session_worktree"])
            .env("AETHYME_WRITTEN_TEST", "1")
            .env("AETHYME_KNOWLEDGE_K2", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let (main, work) = (base.join("main"), base.join("work"));
    std::fs::create_dir(&main).unwrap();
    git(&main, &["init", "-q"]);
    std::fs::write(
        main.join("RULES.md"),
        "Always queue builds\nNever skip checks\n",
    )
    .unwrap();
    git(&main, &["add", "RULES.md"]);
    git(&main, &["commit", "-qm", "rules"]);
    let snapshot = store::load(&main).unwrap();
    let selection = json!({"domain":"product","documents":[
        {"slug":"queue","kind":"requirement","title":"Queue","language":"en","path":"RULES.md","first":1,"last":1},
        {"slug":"checks","kind":"decision","title":"Checks","language":"en","path":"RULES.md","first":2,"last":2}]});
    let curate = |selection: &Value, confirm: &str| {
        let parsed = serde_json::from_value(selection.clone()).unwrap();
        curate::run(&main, &snapshot, parsed, confirm).unwrap()
    };
    let preview = curate(&selection, "preview");
    let chosen = &preview["result"]["selection"];
    curate(
        chosen,
        preview["result"]["candidate_revision"].as_str().unwrap(),
    );
    let id = |i: usize| chosen["documents"][i]["id"].as_str().unwrap().to_owned();
    let (queue, checks) = (id(0), id(1));
    git(&main, &["add", ".aethyme"]);
    git(&main, &["commit", "-qm", "catalogue"]);
    git(&main, &["worktree", "add", "-q", work.to_str().unwrap()]);
    let common = main.join(".git");
    aethyme_graph_storage::mark_broker_managed_graph(&common).unwrap();

    // Nothing was asked yet: closing names both rules and an answer is ignored.
    let changed = vec!["RULES.md".to_owned()];
    assert_eq!(due(&work, &common, &changed).unwrap().len(), 2);
    assert_eq!(answer(&common, "approve 1"), None);
    assert_eq!(apply::apply(&work, &common), Err("approval_required"));

    let ids = [queue.clone(), checks.clone()];
    let asked = ask::ask(&work, &common, &ids).unwrap();
    let message = asked["result"]["message"].as_str().unwrap();
    assert!(
        message.contains("Always queue builds")
            && message.contains("\n! aethyme knowledge approve 1 2\n")
    );
    assert_eq!(ask::ask(&work, &common, &ids).unwrap(), asked);
    assert!(due(&work, &common, &changed).unwrap().is_empty());
    assert_eq!(apply::apply(&work, &common), Err("approval_required"));

    // One unknown number records nothing at all.
    let number = asked["result"]["questions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["id"] == queue)
        .unwrap()["number"]
        .clone();
    assert!(
        answer(&common, &format!("approve {number} 99"))
            .unwrap()
            .contains("No answer was recorded")
    );
    assert_eq!(apply::apply(&work, &common), Err("approval_required"));
    assert!(
        answer(&common, &format!("approve {number}"))
            .unwrap()
            .contains("knowledge apply")
    );

    // The managed main checkout stays read-only. The session worktree does not.
    assert_eq!(apply::apply(&main, &common), Err("denied"));
    let before = store::load(&work).unwrap();
    assert!(approved(&common, &before, &before).unwrap().is_empty());
    let done = apply::apply(&work, &common).unwrap();
    assert_eq!(done["result"]["approved"], json!([queue]));
    let after = store::load(&work).unwrap();
    let official = |id: &str| after.entries[id].resource.as_ref().unwrap().authoritative();
    assert!(official(&queue) && !official(&checks));
    assert_eq!(
        approved(&common, &before, &after).unwrap(),
        [queue.clone()].into()
    );

    // Approval follows the wording: a move keeps it, an edit loses it.
    let mut moved = after.clone();
    let entry = moved.entries.get_mut(&queue).unwrap();
    entry.node.source.as_mut().unwrap().start_line += 7;
    entry.node.source.as_mut().unwrap().end_line += 7;
    assert_eq!(approved(&common, &before, &moved).unwrap().len(), 1);
    let entry = moved.entries.get_mut(&queue).unwrap();
    entry.resource.as_mut().unwrap().editions[0].body.push('!');
    assert!(approved(&common, &before, &moved).unwrap().is_empty());

    // Another machine has no answers. The approved base vouches for the wording.
    let elsewhere = base.join("elsewhere");
    assert!(approved(&elsewhere, &before, &after).unwrap().is_empty());
    assert_eq!(approved(&elsewhere, &after, &after).unwrap().len(), 1);

    // Refreshing the catalogue keeps approval after a move and drops it after an edit.
    let clone = base.join("clone");
    git(&work, &["add", ".aethyme"]);
    git(&work, &["commit", "-qm", "approve"]);
    git(&base, &["clone", "-q", work.to_str().unwrap(), "clone"]);
    let refresh = |text: &str, first: u32| {
        std::fs::write(clone.join("RULES.md"), text).unwrap();
        git(&clone, &["commit", "-qam", "edit"]);
        let mut selection = chosen.clone();
        for i in 0..2 {
            for key in ["first", "last"] {
                selection["documents"][i][key] = json!(first + i as u32);
            }
        }
        let snapshot = store::load(&clone).unwrap();
        let parse = || serde_json::from_value(selection.clone()).unwrap();
        let preview = curate::run(&clone, &snapshot, parse(), "preview").unwrap();
        let token = preview["result"]["candidate_revision"].as_str().unwrap();
        curate::run(&clone, &snapshot, parse(), token).unwrap();
        let entries = store::load(&clone).unwrap().entries;
        entries[&queue].resource.as_ref().unwrap().authoritative()
    };
    assert!(refresh(
        "# Rules\nAlways queue builds\nNever skip checks\n",
        2
    ));
    assert!(!refresh(
        "# Rules\nSometimes queue builds\nNever skip checks\n",
        2
    ));
}
