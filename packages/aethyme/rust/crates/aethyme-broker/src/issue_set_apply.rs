//! Crash-safe issue-set application. The backend owns GitHub policy and
//! coordinated writes; this layer owns the per-set lock and create journal.

use crate::issue_set::{Entry, ValidatedManifest};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

mod apply;
mod journal;

pub(crate) use apply::apply;
pub(crate) use apply::plan;
use journal::open_journal;
use journal::save;

/// A backend must make reads for the target repository, verify exact markers,
/// and journal each GitHub write through the coordinator. Ensure operations
/// must succeed without mutating an already-present relationship.
pub(crate) trait IssueSetBackend {
    fn validate_labels(&mut self, labels: &BTreeSet<String>) -> Result<(), String>;
    fn find_marker(&mut self, marker: &str) -> Result<Vec<u64>, String>;
    fn has_marker(&mut self, number: u64, marker: &str) -> Result<bool, String>;
    fn create(&mut self, entry: &Entry, marker: &str) -> Result<u64, String>;
    fn update(&mut self, number: u64, entry: &Entry, body: &str) -> Result<(), String>;
    /// Returns false only when the native endpoint is unavailable.
    fn ensure_sub_issue(&mut self, parent: u64, child: u64) -> Result<bool, String>;
    fn ensure_dependency(&mut self, issue: u64, blocked_by: u64) -> Result<bool, String>;
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    repository: String,
    set_id: String,
    /// Set before create, cleared only after its number is persisted.
    pending: BTreeSet<String>,
    numbers: BTreeMap<String, u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        issues: BTreeMap<u64, (String, String)>,
        links: BTreeSet<(u64, u64)>,
        dependencies: BTreeSet<(u64, u64)>,
        create_calls: usize,
        lose_create_response: bool,
        duplicate_create_number: bool,
        native_unavailable: bool,
        wrong_create_marker: bool,
    }
    impl IssueSetBackend for Fake {
        fn validate_labels(&mut self, _labels: &BTreeSet<String>) -> Result<(), String> {
            Ok(())
        }
        fn find_marker(&mut self, marker: &str) -> Result<Vec<u64>, String> {
            Ok(self
                .issues
                .iter()
                .filter(|(_, (body, _))| body.contains(marker))
                .map(|(id, _)| *id)
                .collect())
        }
        fn has_marker(&mut self, number: u64, marker: &str) -> Result<bool, String> {
            Ok(self
                .issues
                .get(&number)
                .is_some_and(|(body, _)| body.contains(marker)))
        }
        fn create(&mut self, entry: &Entry, marker: &str) -> Result<u64, String> {
            self.create_calls += 1;
            let id = if self.duplicate_create_number {
                101
            } else {
                self.create_calls as u64 + 100
            };
            let stored_marker = if self.wrong_create_marker {
                "unrelated"
            } else {
                marker
            };
            self.issues
                .insert(id, (stored_marker.into(), entry.title.clone()));
            if self.lose_create_response {
                self.lose_create_response = false;
                return Err("lost response".into());
            }
            Ok(id)
        }
        fn update(&mut self, number: u64, entry: &Entry, body: &str) -> Result<(), String> {
            self.issues
                .insert(number, (body.into(), entry.title.clone()));
            Ok(())
        }
        fn ensure_sub_issue(&mut self, parent: u64, child: u64) -> Result<bool, String> {
            if self.native_unavailable {
                return Ok(false);
            }
            self.links.insert((parent, child));
            Ok(true)
        }
        fn ensure_dependency(&mut self, issue: u64, blocked_by: u64) -> Result<bool, String> {
            if self.native_unavailable {
                return Ok(false);
            }
            self.dependencies.insert((issue, blocked_by));
            Ok(true)
        }
    }
    fn fixture() -> (tempfile::TempDir, ValidatedManifest) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("parent.md"), "Child {{child}}").unwrap();
        std::fs::write(dir.path().join("child.md"), "Parent {{epic}}").unwrap();
        let path = dir.path().join("set.toml");
        std::fs::write(
            &path,
            r#"set_id = "sample"
[parent]
key = "epic"
title = "Epic"
body_file = "parent.md"
[[issues]]
key = "child"
title = "Child"
body_file = "child.md"
depends_on = ["epic"]
"#,
        )
        .unwrap();
        let manifest = ValidatedManifest::load(&path).unwrap();
        (dir, manifest)
    }
    #[test]
    fn applies_and_reruns_without_new_issues() {
        let (dir, manifest) = fixture();
        let mut backend = Fake::default();
        let numbers = apply(&manifest, dir.path(), "owner/repo", &mut backend).unwrap();
        assert_eq!(backend.create_calls, 2);
        assert_eq!(
            backend.links,
            BTreeSet::from([(numbers["epic"], numbers["child"])])
        );
        assert_eq!(
            backend.dependencies,
            BTreeSet::from([(numbers["child"], numbers["epic"])])
        );
        assert!(
            backend.issues[&numbers["epic"]]
                .0
                .contains(&format!("Child #{}", numbers["child"]))
        );
        assert_eq!(
            apply(&manifest, dir.path(), "owner/repo", &mut backend).unwrap(),
            numbers
        );
        assert_eq!(backend.create_calls, 2);
        assert_eq!(
            apply(&manifest, dir.path(), "Owner/Repo", &mut backend).unwrap(),
            numbers
        );
        assert_eq!(backend.create_calls, 2);
    }
    #[test]
    fn plan_is_read_only_and_matches_apply_recovery_state() {
        let (dir, manifest) = fixture();
        let mut backend = Fake::default();
        let planned = plan(&manifest, dir.path(), "owner/repo", &mut backend).unwrap();
        assert_eq!(
            planned.values().filter(|number| number.is_none()).count(),
            2
        );
        assert_eq!(backend.create_calls, 0);
        let numbers = apply(&manifest, dir.path(), "owner/repo", &mut backend).unwrap();
        let planned = plan(&manifest, dir.path(), "owner/repo", &mut backend).unwrap();
        assert_eq!(planned["epic"], Some(numbers["epic"]));
        assert_eq!(planned["child"], Some(numbers["child"]));
        assert_eq!(backend.create_calls, 2);
    }
    #[test]
    fn unavailable_native_relationships_fall_back_without_duplicates() {
        let (dir, manifest) = fixture();
        let mut backend = Fake {
            native_unavailable: true,
            ..Fake::default()
        };
        let numbers = apply(&manifest, dir.path(), "owner/repo", &mut backend).unwrap();
        assert!(
            backend.issues[&numbers["epic"]]
                .0
                .contains(&format!("- [ ] #{}", numbers["child"]))
        );
        assert!(
            backend.issues[&numbers["child"]]
                .0
                .contains(&format!("Depends on: #{}", numbers["epic"]))
        );
        let original = backend.issues.clone();
        apply(&manifest, dir.path(), "owner/repo", &mut backend).unwrap();
        assert_eq!(backend.issues, original);
        assert_eq!(backend.create_calls, 2);
    }
    #[test]
    fn refuses_relationships_when_create_returns_an_unmarked_issue() {
        let (dir, manifest) = fixture();
        let mut backend = Fake {
            wrong_create_marker: true,
            ..Fake::default()
        };
        let error = apply(&manifest, dir.path(), "owner/repo", &mut backend).unwrap_err();
        assert!(error.contains("expected marker"));
        assert!(backend.links.is_empty());
        assert!(backend.dependencies.is_empty());
    }
    #[test]
    fn refuses_a_duplicate_issue_number_returned_by_create() {
        let (dir, manifest) = fixture();
        let mut backend = Fake {
            duplicate_create_number: true,
            ..Fake::default()
        };
        let error = apply(&manifest, dir.path(), "owner/repo", &mut backend).unwrap_err();
        assert!(error.contains("duplicate issue number"));
        assert!(backend.links.is_empty());
        assert!(backend.dependencies.is_empty());
    }
    #[test]
    fn interrupted_create_is_adopted_when_marker_is_found() {
        let (dir, manifest) = fixture();
        let mut backend = Fake {
            lose_create_response: true,
            ..Fake::default()
        };
        assert!(apply(&manifest, dir.path(), "owner/repo", &mut backend).is_err());
        let numbers = apply(&manifest, dir.path(), "owner/repo", &mut backend).unwrap();
        assert_eq!(numbers["epic"], 101);
        assert_eq!(backend.create_calls, 2);
    }
    #[test]
    fn uncertain_create_without_visible_marker_never_retries_blindly() {
        let (dir, manifest) = fixture();
        let mut backend = Fake {
            lose_create_response: true,
            ..Fake::default()
        };
        assert!(apply(&manifest, dir.path(), "owner/repo", &mut backend).is_err());
        backend.issues.clear();
        let error = plan(&manifest, dir.path(), "owner/repo", &mut backend).unwrap_err();
        assert!(error.contains("unknown outcome"));
        let error = apply(&manifest, dir.path(), "owner/repo", &mut backend).unwrap_err();
        assert!(error.contains("unknown outcome"));
        assert_eq!(backend.create_calls, 1);
    }
}
