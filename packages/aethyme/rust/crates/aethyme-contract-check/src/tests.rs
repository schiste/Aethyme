//! The checker's library entry points, which the binary does not reach.

use std::path::Path;

use crate::contract_check::{
    DEFAULT_CONSUMERS_DOC, preflight_submit_decision, touched_symbols_for_classification,
};

fn write_doc(repo: &Path, text: &str) {
    let path = repo.join(DEFAULT_CONSUMERS_DOC);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn removal() -> Vec<String> {
    [
        "diff --git a/code.txt b/code.txt",
        "--- a/code.txt",
        "+++ b/code.txt",
        "@@ -1 +0,0 @@",
        "-call tracked_symbol",
    ]
    .map(String::from)
    .to_vec()
}

#[test]
fn classification_names_the_touched_symbols() {
    let repo = tempfile::tempdir().unwrap();
    let classify =
        || touched_symbols_for_classification(repo.path(), DEFAULT_CONSUMERS_DOC, &removal());
    assert_eq!(classify(), Ok(Vec::new()), "no registry, nothing tracked");

    write_doc(repo.path(), "nothing tracked\n");
    assert!(
        classify()
            .unwrap_err()
            .contains("could not extract tracked symbols")
    );

    write_doc(repo.path(), "`tracked_symbol`\n");
    assert_eq!(classify(), Ok(vec!["tracked_symbol".to_string()]));
}

#[test]
fn an_unreadable_registry_is_reported() {
    let repo = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(repo.path().join(DEFAULT_CONSUMERS_DOC)).unwrap();
    let classified =
        touched_symbols_for_classification(repo.path(), DEFAULT_CONSUMERS_DOC, &removal());
    assert!(classified.unwrap_err().starts_with("could not read "));
    let preflight = preflight_submit_decision(repo.path(), "HEAD", "");
    assert!(preflight.unwrap_err().starts_with("could not read "));
}

#[test]
fn preflight_without_tracked_symbols_cannot_refuse() {
    let repo = tempfile::tempdir().unwrap();
    assert_eq!(
        preflight_submit_decision(repo.path(), "HEAD", ""),
        Ok(Ok(()))
    );

    write_doc(repo.path(), "nothing tracked\n");
    let preflight = preflight_submit_decision(repo.path(), "HEAD", "");
    assert!(
        preflight
            .unwrap_err()
            .contains("could not extract tracked symbols")
    );
}
