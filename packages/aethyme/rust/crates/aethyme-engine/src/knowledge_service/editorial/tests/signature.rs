//! Ratification records an approval only for a detached signature by a listed
//! reviewer over the exact statement of this candidate.
use super::super::*;
use crate::knowledge_service::test_support::*;
use std::path::{Path, PathBuf};
use std::process::Command;

const TEST: &str = concat!(
    module_path!(),
    "::only_a_listed_reviewers_signature_over_this_candidate_ratifies"
);
const REVIEWER: &str = "owner@example.invalid";

fn keygen(args: &[&str]) {
    let output = Command::new("/usr/bin/ssh-keygen")
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

fn call(root: &Path, request: &Value) -> Value {
    handle(root, &request.to_string(), true)
}

fn request(root: &Path, id: &str, action: &str) -> Value {
    json!({"schema_version":1,"operation":"editorial","request":id,
        "revision":store::load(root).unwrap().revision,"edit":{"action":action}})
}

fn body() {
    let root = std::env::current_dir().unwrap().canonicalize().unwrap();
    let keys = PathBuf::from(std::env::var_os("SIGN_KEYS").unwrap());
    let case = std::env::var("SIGN_CASE").unwrap();
    let id = curate(&root, &selection()).remove(0);
    let inspect = call(&root, &request(&root, &id, "inspect"));
    assert_eq!(
        inspect["result"]["actions"],
        json!(["propose", "correct", "submit"])
    );
    let submit = call(&root, &request(&root, &id, "submit"));
    let done = call(&root, &submit["result"]["confirmation"]);
    assert_eq!(done["status"], "ok", "{done}");
    let inspect = call(&root, &request(&root, &id, "inspect"));
    assert_eq!(
        inspect["result"]["actions"],
        json!(["propose", "correct", "ratify", "return"])
    );

    let preview = call(&root, &request(&root, &id, "ratify"));
    assert_eq!(preview["result"]["requires_signature"], true, "{preview}");
    let statement = preview["result"]["statement"].as_str().unwrap();
    let candidate = preview["result"]["candidate_revision"].as_str().unwrap();
    let base = preview["result"]["base_revision"].as_str().unwrap();
    assert!(statement.starts_with("aethyme-review-v1\n"));
    assert!(statement.ends_with(&format!("\n{base}\n{candidate}\n{id}\n")));
    let message = keys.join("statement");
    let signed = if case == "another statement" {
        statement.replace(candidate, base)
    } else {
        statement.to_owned()
    };
    std::fs::write(&message, signed).unwrap();
    let namespace = if case == "another namespace" {
        "git"
    } else {
        "aethyme-review"
    };
    let key = keys.join("key");
    keygen(&[
        "-q",
        "-Y",
        "sign",
        "-n",
        namespace,
        "-f",
        key.to_str().unwrap(),
        message.to_str().unwrap(),
    ]);
    if case == "signers inside the checkout" {
        std::fs::copy(keys.join("signers"), root.join("signers")).unwrap();
    }

    let before = store::load(&root).unwrap().revision;
    let done = call(&root, &preview["result"]["confirmation"]);
    let after = store::load(&root).unwrap();
    let official = after.entries[&id]
        .resource
        .as_ref()
        .unwrap()
        .authoritative();
    if case == "signed" {
        assert_eq!(done["status"], "ok", "{done}");
        assert!(official);
        assert_eq!(done["revision"], after.revision.as_str());
        assert_eq!(after.revision, candidate);
        assert!(done["result"]["confirmation"].is_null());
    } else {
        assert_eq!(done["status"], "approval_required", "{case}: {done}");
        assert!(!official, "{case}");
        assert_eq!(after.revision, before);
    }
}

#[test]
#[cfg(unix)]
fn only_a_listed_reviewers_signature_over_this_candidate_ratifies() {
    if is_child() {
        return body();
    }
    for case in [
        "signed",
        "another statement",
        "another namespace",
        "unlisted reviewer",
        "unsafe reviewer name",
        "no reviewer",
        "no signature file",
        "signers inside the checkout",
        "relative signers",
    ] {
        let (_dir, root) = repo(&[("NOTES.md", NOTES)]);
        let keys = tempfile::tempdir().unwrap();
        let held = keys.path().canonicalize().unwrap();
        let key = held.join("key");
        keygen(&["-q", "-t", "ed25519", "-N", "", "-f", key.to_str().unwrap()]);
        let public = std::fs::read_to_string(held.join("key.pub")).unwrap();
        std::fs::write(held.join("signers"), format!("{REVIEWER} {public}")).unwrap();
        let path = |file: PathBuf| file.to_str().unwrap().to_owned();
        let signers = match case {
            "signers inside the checkout" => path(root.join("signers")),
            "relative signers" => "signers".to_owned(),
            _ => path(held.join("signers")),
        };
        let signature = if case == "no signature file" {
            path(held.join("absent.sig"))
        } else {
            path(held.join("statement.sig"))
        };
        let reviewer = match case {
            "unlisted reviewer" => "other@example.invalid",
            "unsafe reviewer name" => "owner name",
            "no reviewer" => "",
            _ => REVIEWER,
        };
        let held = path(held);
        let checkout = path(root.clone());
        let mut env = ALL.to_vec();
        env.extend([
            ("AETHYME_KNOWLEDGE_EDITOR_ROOT", checkout.as_str()),
            ("AETHYME_KNOWLEDGE_SIGNERS", signers.as_str()),
            ("AETHYME_KNOWLEDGE_SIGNATURE", signature.as_str()),
            ("AETHYME_KNOWLEDGE_REVIEWER", reviewer),
            ("SIGN_KEYS", held.as_str()),
            ("SIGN_CASE", case),
        ]);
        spawn_in(&root, TEST, &env, b"");
    }
}
