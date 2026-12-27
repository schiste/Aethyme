//! `knowledge publish` above 64 documents: the exact limits and one over them.
use crate::knowledge_delivery_fixture::git;
use crate::knowledge_publish_cli::publish;
use aethyme_graph_storage::knowledge as store;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const LIMIT: usize = 512 * 1024;

/// A linked worktree whose committed notes have one rule per line, and `count`
/// documents that each quote their own line. Wide lines are split over several
/// files, each under the 256 KiB a source file may be.
fn repository(base: &Path, count: usize, width: usize) -> (PathBuf, PathBuf, Value) {
    let (main, work, scratch) = (base.join("main"), base.join("work"), base.join("scratch"));
    std::fs::create_dir_all(main.join("docs")).unwrap();
    std::fs::create_dir_all(&scratch).unwrap();
    let per_file = if width == 0 { 600 } else { 100 };
    let path = |line: usize| match (line - 1) / per_file {
        0 => "docs/rules.md".to_owned(),
        file => format!("docs/rules{file}.md"),
    };
    for start in (1..=600).step_by(per_file) {
        let note: String = (start..start + per_file)
            .map(|line| format!("Rule {line} keeps ledger {line}. {}\n", "x".repeat(width)))
            .collect();
        std::fs::write(main.join(path(start)), note).unwrap();
    }
    git(&main, &["init", "-q", "-b", "main"]);
    git(&main, &["add", "-A"]);
    git(&main, &["commit", "-qm", "note"]);
    git(&main, &["worktree", "add", "-q", work.to_str().unwrap()]);
    std::fs::create_dir_all(work.join(".aethyme/knowledge")).unwrap();
    let documents: Vec<Value> = (1..=count)
        .map(|line| {
            json!({"slug":format!("rule-{line}"),"kind":"requirement","title":"Ledger",
                "language":"en","path":path(line),
                "first":(line - 1) % per_file + 1,"last":(line - 1) % per_file + 1})
        })
        .collect();
    let selection = json!({"domain":"product","documents":documents});
    (work, scratch, selection)
}

/// Preview a selection that must be refused, naming every part, with nothing
/// written.
fn refused(work: &Path, scratch: &Path, selection: &str, parts: &[&str]) {
    std::fs::write(work.join(".aethyme/knowledge/selection.json"), selection).unwrap();
    let reply = publish(work, scratch, &["--allow-write"]);
    assert_eq!(reply["status"], "invalid", "{reply}");
    let detail = reply["detail"].as_str().unwrap_or_default();
    for part in parts {
        assert!(detail.contains(part), "{part}: {reply}");
    }
    assert!(!work.join(".aethyme/knowledge/manifest.json").exists());
}

#[test]
fn publishes_512_documents_in_one_write_and_keeps_ids_and_approvals() {
    let host = tempfile::tempdir().unwrap();
    let base = host.path().canonicalize().unwrap();
    // The whole write is larger than one canonical JSON document may be.
    let (work, scratch, selection) = repository(&base, 512, 2400);
    let catalogue = work.join(".aethyme/knowledge");
    std::fs::write(catalogue.join("selection.json"), selection.to_string()).unwrap();
    let apply = |args: &[&str]| {
        let preview = publish(&work, &scratch, &[&["--allow-write"], args].concat());
        assert_eq!(preview["result"]["preview"], true, "{preview}");
        let digest = preview["result"]["digest"].as_str().unwrap().to_owned();
        publish(&work, &scratch, &["--allow-write", "--confirm", &digest])
    };
    let commit = || {
        git(&work, &["add", "-f", "docs", ".aethyme/knowledge"]);
        git(&work, &["commit", "-qm", "catalogue"]);
    };
    let manifest = || std::fs::read(catalogue.join("manifest.json")).unwrap();
    let ids = |reply: &Value| -> Vec<String> {
        let documents = reply["result"]["selection"]["documents"]
            .as_array()
            .unwrap();
        documents
            .iter()
            .map(|d| d["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let applied = apply(&[]);
    assert_eq!(applied["result"]["preview"], false, "{applied}");
    let first = ids(&applied);
    assert_eq!(first.len(), 512);
    assert_eq!(store::load(&work).unwrap().entries.len(), 513);
    commit();

    let before = manifest();
    let again = publish(&work, &scratch, &["--allow-write"]);
    assert_eq!(again["status"], "unchanged", "{again}");
    assert_eq!(manifest(), before);

    let approved = BTreeSet::from([first[64].clone()]);
    let revision = applied["revision"].as_str().unwrap();
    store::approve(&work, revision, &approved).unwrap();
    commit();
    let note = std::fs::read_to_string(work.join("docs/rules.md")).unwrap();
    let note = note
        .replace("Rule 1 keeps", "Rule 1 drops")
        .replace("Rule 65 keeps", "Rule 65 drops");
    std::fs::write(work.join("docs/rules.md"), note).unwrap();
    commit();
    let before = manifest();
    let held = publish(&work, &scratch, &["--allow-write"]);
    assert_eq!(
        held["result"]["needs_decision"][1]["id"],
        first[64].as_str()
    );
    let blocked = publish(&work, &scratch, &["--allow-write", "--refresh", &first[64]]);
    assert_eq!(blocked["status"], "blocked", "{blocked}");
    assert_eq!(manifest(), before);

    let refreshed = apply(&["--refresh", &first[0]]);
    assert_eq!(ids(&refreshed), first, "{}", refreshed["status"]);
    let after = store::load(&work).unwrap();
    assert_eq!(after.entries.len(), 513);
    let authoritative: Vec<&String> = after
        .entries
        .iter()
        .filter(|(_, e)| e.resource.as_ref().is_some_and(|r| r.authoritative()))
        .map(|(id, _)| id)
        .collect();
    assert_eq!(authoritative, [&first[64]]);
}

#[test]
fn every_limit_names_itself_and_writes_nothing() {
    let host = tempfile::tempdir().unwrap();
    let base = host.path().canonicalize().unwrap();
    let (work, scratch, many) = repository(&base, 513, 0);
    refused(&work, &scratch, &many.to_string(), &["513", "512"]);
    // One bad passage among 512 leaves the other 511 unwritten.
    let mut most = many.clone();
    most["documents"].as_array_mut().unwrap().truncate(512);
    most["documents"][511]["first"] = json!(601);
    most["documents"][511]["last"] = json!(601);
    refused(&work, &scratch, &most.to_string(), &[]);
    most["documents"][511]["first"] = json!(1);
    most["documents"][511]["last"] = json!(81);
    refused(&work, &scratch, &most.to_string(), &["81", "80"]);

    let mut some = many.clone();
    some["documents"].as_array_mut().unwrap().truncate(65);
    let mut padded = some.to_string();
    padded.push_str(&" ".repeat(LIMIT - padded.len()));
    let over = format!("{padded} ");
    refused(&work, &scratch, &over, &["524289", "524288"]);
    let file = work.join(".aethyme/knowledge/selection.json");
    std::fs::write(&file, &padded).unwrap();
    let exact = publish(&work, &scratch, &["--allow-write"]);
    assert_eq!(exact["result"]["preview"], true, "{exact}");

    // Short enough to read, too long once rewritten with its IDs.
    let slug = |n: usize| format!("{}{:03}", "a".repeat(62), n % 512);
    let linked: Vec<Value> = (0..512)
        .map(|n| {
            let references: Vec<String> = (1..=12).map(|step| slug(n + step)).collect();
            json!({"slug":slug(n),"title":"T","language":"en","path":"docs/rules.md",
                "first":n + 1,"last":n + 1,"references":references})
        })
        .collect();
    let linked = json!({"domain":"product","documents":linked}).to_string();
    assert!(linked.len() <= LIMIT, "{}", linked.len());
    refused(&work, &scratch, &linked, &["with its IDs", "524288"]);

    // Without the write switches nothing happens, and reading stays off.
    std::fs::write(&file, some.to_string()).unwrap();
    let router = |args: &[&str], input: &str| -> Value {
        let mut command = Command::new(env!("CARGO_BIN_EXE_aethyme"));
        for name in ["K2", "K4", "K6", "M0"] {
            command.env_remove(format!("AETHYME_KNOWLEDGE_{name}"));
        }
        if args[1] == "curate" {
            command.envs([("AETHYME_KNOWLEDGE_K6", "1"), ("AETHYME_KNOWLEDGE_K2", "1")]);
        }
        let mut child = command
            .current_dir(if args[1] == "curate" {
                base.join("main")
            } else {
                work.clone()
            })
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // A refused command may close its input before reading it.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let out = child.wait_with_output().unwrap();
        serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{out:?}"))
    };
    let off = router(&["knowledge", "publish", "--allow-write", "--json"], "");
    assert_eq!(off["status"], "denied", "{off}");
    let coverage = router(&["knowledge", "coverage", "--json"], "");
    assert_eq!(coverage["result"]["reading_enabled"], false, "{coverage}");
    assert_eq!(
        coverage["result"]["documents"],
        json!({"used":65,"allowed":512})
    );

    // A request keeps the smaller limit.
    let curate = ["knowledge", "curate", "--allow-write", "initial", "preview"];
    let reply = router(&curate, &some.to_string());
    let detail = reply["detail"].as_str().unwrap_or_default();
    assert!(detail.contains("65") && detail.contains("64"), "{reply}");
    some["documents"].as_array_mut().unwrap().truncate(64);
    assert_eq!(router(&curate, &some.to_string())["status"], "ok");
}
