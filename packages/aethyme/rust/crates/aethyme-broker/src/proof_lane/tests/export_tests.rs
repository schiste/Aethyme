use std::time::Duration;

use super::repo_with;
use crate::proof_lane::export::export_within;

#[test]
fn an_export_that_outlives_its_deadline_is_abandoned_and_cleaned_up() {
    let (dir, head) = repo_with(&[("src/a.py", "x = 1\n")]);
    let root = dir.path().canonicalize().unwrap();
    let scratch = tempfile::tempdir().unwrap();

    let exported = export_within(&root, &head, scratch.path(), Duration::from_secs(60)).unwrap();
    assert!(exported.join("src/a.py").is_file());

    let error = export_within(&root, &head, scratch.path(), Duration::ZERO).unwrap_err();
    assert!(error.contains("timed out"), "{error}");
    let leftovers: Vec<_> = std::fs::read_dir(scratch.path())
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(leftovers.len(), 1, "only the first export remains");
}
