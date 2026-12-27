//! One `git stash list` per stash set, within one process.
//!
//! Proof 3 asks whether a stash was made on a session's branch, and every
//! call lists the stashes of the main checkout: on the busiest repository
//! that was hundreds of identical `git stash list` children per run. The
//! listing is repository-wide, so one answer serves every checkout while
//! the stash set has not changed.
//!
//! "Has not changed" is read from the files the ref backend rewrites on a
//! stash push, drop or clear, never from Git:
//!
//! - **files backend** (the default): the reflog `logs/refs/stash`, the loose
//!   ref `refs/stash` and `packed-refs`. A file that does not exist is a
//!   value, not a failure: a repository with no stash has none of them.
//! - **reftable backend**: none of those files exist, so a key built from
//!   them would be constant and answer "no stash" forever. The key is
//!   `reftable/tables.list`, which is rewritten on every ref update (so it
//!   changes often; that only costs a re-listing).
//!
//! Anything the key cannot prove is a miss and runs Git: an unknown ref
//! backend, an unreadable file, a stat error, a Git directory that is not a
//! directory. An entry is also dropped after [`MEMO_MAX_AGE`]. Entries live
//! in process memory only; nothing is persisted.
//!
//! Counters: `proof_stash_list_memo_hit` and `proof_stash_list_memo_miss`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

mod listing;
mod ref_state;
mod store;
#[cfg(test)]
use store::CLOCK_SKEW;

#[cfg(test)]
use listing::stash_key;
pub(super) use listing::stash_listing;
use ref_state::RefBackend;
use ref_state::ref_backend;
#[cfg(unix)]
use ref_state::stamp;
#[cfg(not(unix))]
use ref_state::stamp;
use store::Entry;
use store::FileStamp;
use store::MEMO_MAX_AGE;
use store::MEMO_MAX_ENTRIES;
use store::memo;
use store::now;

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::process::Command;

    fn git(root: &Path, args: &[&str]) -> String {
        let mut command = Command::new("git");
        let git_keys = std::env::vars_os()
            .map(|(key, _)| key)
            .filter(|key| key.to_string_lossy().starts_with("GIT_"))
            .collect::<Vec<_>>();
        for key in git_keys {
            command.env_remove(key);
        }
        let output = command
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// A repository with one tracked file; `None` when this Git cannot make
    /// one with `format`.
    fn repository(format: &str) -> Option<(tempfile::TempDir, PathBuf)> {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repository");
        std::fs::create_dir_all(&root).unwrap();
        let init = Command::new("git")
            .args([
                "init",
                "-q",
                "-b",
                "main",
                &format!("--ref-format={format}"),
            ])
            .arg(&root)
            .output()
            .unwrap();
        if !init.status.success() {
            assert!(
                std::env::var_os("AETHYME_REQUIRE_REFTABLE").is_none()
                    && std::env::var_os("CI").is_none()
                    || format != "reftable",
                "this Git cannot init with --ref-format=reftable but the run requires it"
            );
            return None;
        }
        std::fs::write(root.join("file"), "one\n").unwrap();
        git(&root, &["add", "file"]);
        git(&root, &["commit", "-qm", "base"]);
        Some((owner, root))
    }

    /// Ask for the listing, counting the `stash list` children that ran.
    fn ask(root: &Path, children: &Cell<u32>) -> String {
        stash_listing(root, || {
            children.set(children.get() + 1);
            Ok(git(root, &["stash", "list", "--format=%gs"]))
        })
        .unwrap()
    }

    fn exercise(format: &str) {
        let Some((_owner, root)) = repository(format) else {
            eprintln!("skipped: this Git cannot init with --ref-format={format}");
            return;
        };
        let children = Cell::new(0);
        assert_eq!(ask(&root, &children), "");
        assert_eq!(ask(&root, &children), "");
        assert_eq!(children.get(), 1, "{format}: untouched means one listing");

        std::fs::write(root.join("file"), "two\n").unwrap();
        git(&root, &["stash", "push", "-q"]);
        let pushed = ask(&root, &children);
        assert!(pushed.starts_with("WIP on main:"), "{format}: {pushed:?}");
        assert_eq!(children.get(), 2, "{format}: a push is seen");
        assert_eq!(ask(&root, &children), pushed);
        assert_eq!(children.get(), 2, "{format}: untouched after the push");

        std::fs::write(root.join("file"), "three\n").unwrap();
        git(&root, &["stash", "push", "-q"]);
        assert_eq!(ask(&root, &children).lines().count(), 2, "{format}");
        assert_eq!(children.get(), 3, "{format}: a second push is seen");

        git(&root, &["stash", "drop", "-q"]);
        assert_eq!(ask(&root, &children).lines().count(), 1, "{format}");
        git(&root, &["stash", "clear"]);
        assert_eq!(ask(&root, &children), "", "{format}: a clear is seen");
        assert_eq!(children.get(), 5, "{format}");
    }

    #[test]
    fn a_stash_change_is_seen_with_the_files_backend() {
        exercise("files");
    }

    #[test]
    fn a_stash_change_is_seen_with_the_reftable_backend() {
        exercise("reftable");
    }

    #[test]
    fn the_reftable_key_is_the_table_list_not_the_missing_stash_files() {
        let Some((_owner, root)) = repository("reftable") else {
            eprintln!("skipped: this Git cannot init with --ref-format=reftable");
            return;
        };
        assert!(!root.join(".git/refs/stash").exists());
        assert!(!root.join(".git/logs/refs/stash").exists());
        assert!(!root.join(".git/packed-refs").exists());
        let key = stash_key(&root).expect("a reftable repository is keyed");
        assert_eq!(key.len(), 1);
        assert!(key[0].is_some(), "keyed on reftable/tables.list");
    }

    #[test]
    fn what_the_key_cannot_prove_is_listed_again() {
        let Some((_owner, root)) = repository("files") else {
            return;
        };
        let children = Cell::new(0);
        ask(&root, &children);
        // An unknown backend (Git itself would refuse it, so the listing is
        // stubbed) and a missing repository are misses.
        let config = root.join(".git/config");
        let original = std::fs::read_to_string(&config).unwrap();
        std::fs::write(
            &config,
            format!("{original}[extensions]\n\trefStorage = future\n"),
        )
        .unwrap();
        assert!(stash_key(&root).is_none());
        let stub = || {
            children.set(children.get() + 1);
            Ok(String::new())
        };
        stash_listing(&root, stub).unwrap();
        stash_listing(&root, stub).unwrap();
        assert_eq!(
            children.get(),
            3,
            "an unknown backend never answers from memory"
        );
        std::fs::write(&config, original).unwrap();
        assert!(stash_key(&root.join("missing")).is_none());
    }

    /// An answer is trusted for [`MEMO_MAX_AGE`] at most. Mutation caught:
    /// an age cap that never expires.
    #[test]
    fn an_answer_older_than_the_cap_is_listed_again() {
        let Some((_owner, root)) = repository("files") else {
            return;
        };
        let children = Cell::new(0);
        ask(&root, &children);
        ask(&root, &children);
        assert_eq!(children.get(), 1);
        CLOCK_SKEW.with(|skew| skew.set(MEMO_MAX_AGE + Duration::from_secs(1)));
        ask(&root, &children);
        CLOCK_SKEW.with(|skew| skew.set(Duration::ZERO));
        assert_eq!(children.get(), 2, "an expired answer is not served");
    }

    /// Each file of the files-backend key decides alone. Mutations caught:
    /// leaving `packed-refs` or `logs/refs/stash` out of the key.
    #[test]
    fn each_files_backend_stash_file_changes_the_key_alone() {
        let Some((_owner, root)) = repository("files") else {
            return;
        };
        let children = Cell::new(0);
        std::fs::write(root.join("file"), "two\n").unwrap();
        git(&root, &["stash", "push", "-q"]);
        assert_eq!(ask(&root, &children).lines().count(), 1);

        // Only packed-refs appears: the loose ref and the reflog stay.
        git(&root, &["pack-refs", "--all", "--no-prune"]);
        assert!(root.join(".git/packed-refs").exists());
        assert!(root.join(".git/refs/stash").exists());
        ask(&root, &children);
        assert_eq!(children.get(), 2, "packed-refs alone changed the key");

        // Packing and pruning the loose ref moves the stash into packed-refs.
        git(&root, &["pack-refs", "--all"]);
        assert_eq!(ask(&root, &children).lines().count(), 1);
        assert_eq!(children.get(), 3, "the loose ref's removal is seen");

        // Only the reflog changes: expiring it empties the listing.
        let before = std::fs::read(root.join(".git/refs/stash")).ok();
        git(&root, &["reflog", "expire", "--expire=all", "refs/stash"]);
        assert_eq!(before, std::fs::read(root.join(".git/refs/stash")).ok());
        assert_eq!(ask(&root, &children), "", "an expired reflog is seen");
        assert_eq!(children.get(), 4, "the reflog alone changed the key");
    }
}
