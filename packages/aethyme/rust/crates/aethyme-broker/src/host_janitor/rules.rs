//! What the janitor may remove, and the removal itself.
//!
//! Every rule names an exact root and an exact shape below it; nothing is
//! chosen by a name pattern outside those roots. Walks never follow a
//! symbolic link, never cross onto another device and stop at the pass
//! deadline (an unfinished walk proposes nothing for that entry). A removal
//! re-reads the entry's recency just before it, refuses a path with a link
//! anywhere between its root and itself, renames a whole entry aside first
//! (the [`crate::storage_ledger::evict`] pattern) and deletes it without
//! following links; single files are unlinked in place, which is atomic.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

mod ages;
mod entry_removal;
mod entry_rules;
mod listing_rules;
mod names;
mod task_outputs;
mod tree_walk;

pub use ages::days_ago;
pub use ages::hours_ago;
use ages::mtime_ms;
pub use entry_removal::remove;
pub use entry_removal::sweep_aside;
pub use entry_rules::second_level;
pub use entry_rules::whole_entries;
pub use listing_rules::child_directories;
pub use listing_rules::old_files_per_child;
pub use listing_rules::shallow_recency;
pub use task_outputs::link_free_below;
pub use task_outputs::task_outputs;
pub use tree_walk::cache_excluded;
use tree_walk::no_protection;
pub use tree_walk::walk;

/// Prefix of an entry renamed aside for removal (swept on the next pass
/// when a deadline interrupted its deletion).
pub const ASIDE_PREFIX: &str = ".aethyme-janitor-evicting-";

/// Directory entries one rule's walk may visit, at most.
pub const WALK_ENTRY_LIMIT: u64 = 2_000_000;

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

const HOUR_MS: u64 = 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleId {
    AgentScratch,
    DerivedData,
    UserCaches,
    CargoRegistryCache,
    CargoRegistrySrc,
    CargoGitCheckouts,
    TaskOutput,
    RustToolchain,
    NodeImage,
}

/// How a candidate goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removal {
    /// The whole directory (or file), renamed aside first.
    Entry,
    /// These old regular files inside the candidate directory, each one
    /// unlinked; directories they leave empty go after them.
    Files(Vec<PathBuf>),
}

/// One proposed removal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub rule: RuleId,
    /// The exact configured root the candidate was found under (trusted).
    pub root: PathBuf,
    pub path: PathBuf,
    pub bytes: u64,
    pub files: u64,
    /// Nothing at or below the path changed after this (epoch ms).
    pub cutoff_ms: u64,
    pub removal: Removal,
}

/// What reports show of a candidate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateView {
    pub rule: RuleId,
    pub path: PathBuf,
    pub bytes: u64,
    pub files: u64,
}

/// Something a rule looked at and kept, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skip {
    pub rule: RuleId,
    pub path: PathBuf,
    pub reason: String,
}

/// Candidates and skips of one or more rules.
#[derive(Debug, Default)]
pub struct Discovery {
    pub candidates: Vec<Candidate>,
    pub skipped: Vec<Skip>,
    /// The pass deadline stopped a walk.
    pub deadline_hit: bool,
}

/// Why a walk stopped without an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkStop {
    Deadline,
    EntryLimit,
}

/// What a walk of one tree found.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Walked {
    /// Regular files unchanged since before the cutoff.
    pub old_files: Vec<PathBuf>,
    pub old_bytes: u64,
    pub total_bytes: u64,
    pub total_files: u64,
    /// The newest modification seen at or below the root (epoch ms).
    pub newest_ms: u64,
    /// A name `protect` flagged was found (the walk stops descending there).
    pub protected: Option<String>,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    pub(crate) fn age(path: &Path, days: u64) {
        let when = SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60 + 60);
        let file = fs::File::options()
            .write(path.is_file())
            .read(true)
            .open(path)
            .unwrap();
        file.set_modified(when).unwrap();
    }

    pub(crate) fn age_hours(path: &Path, hours: u64) {
        let when = SystemTime::now() - Duration::from_secs(hours * 60 * 60 + 60);
        let file = fs::File::options()
            .write(path.is_file())
            .read(true)
            .open(path)
            .unwrap();
        file.set_modified(when).unwrap();
    }

    fn later() -> Instant {
        Instant::now() + Duration::from_secs(60)
    }

    fn write(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn cache_exclusions_keep_apple_and_aethyme() {
        for name in [
            "com.apple.Safari",
            "CloudKit",
            "FamilyCircle",
            "Aethyme",
            "aethyme",
        ] {
            assert!(cache_excluded(name), "{name}");
        }
        for name in ["Homebrew", "pip", "com.google.Chrome", "AethymeX"] {
            assert!(!cache_excluded(name), "{name}");
        }
    }

    #[test]
    fn old_files_rule_proposes_only_old_regular_files_and_never_follows_links() {
        let tmp = tempfile::tempdir().unwrap();
        let caches = tmp.path().join("Caches");
        let outside = tmp.path().join("outside");
        write(&caches.join("Tool/old.bin"), b"old-bytes");
        write(&caches.join("Tool/deep/older.bin"), b"older");
        write(&caches.join("Tool/fresh.bin"), b"fresh");
        write(&outside.join("victim.bin"), b"must survive");
        age(&caches.join("Tool/old.bin"), 40);
        age(&caches.join("Tool/deep/older.bin"), 40);
        age(&outside.join("victim.bin"), 400);
        std::os::unix::fs::symlink(&outside, caches.join("Tool/link")).unwrap();
        std::os::unix::fs::symlink(&outside, caches.join("Linked")).unwrap();
        write(&caches.join("com.apple.thing/x"), b"apple");
        age(&caches.join("com.apple.thing/x"), 400);
        let mut out = Discovery::default();
        let cutoff = days_ago(crate::storage_ledger::now_ms(), 30);
        old_files_per_child(
            RuleId::UserCaches,
            &caches,
            cutoff,
            later(),
            &|name, _| cache_excluded(name).then_some("excluded"),
            &mut out,
        );
        assert_eq!(out.candidates.len(), 1, "{:?}", out.candidates);
        let candidate = &out.candidates[0];
        assert_eq!(candidate.path, caches.join("Tool"));
        assert_eq!(candidate.files, 2);
        assert_eq!(out.skipped.len(), 1, "{:?}", out.skipped);
        let removed = remove(candidate, &|_| None, &mut || {}, later()).unwrap();
        assert_eq!(removed.files, 2);
        assert!(!caches.join("Tool/old.bin").exists());
        assert!(!caches.join("Tool/deep").exists(), "emptied directories go");
        assert!(caches.join("Tool/fresh.bin").exists());
        assert!(outside.join("victim.bin").exists(), "link targets survive");
        assert!(fs::symlink_metadata(caches.join("Tool/link")).is_ok());
    }

    #[test]
    fn a_file_touched_after_discovery_is_refused_at_removal() {
        let tmp = tempfile::tempdir().unwrap();
        let caches = tmp.path().join("Caches");
        write(&caches.join("Tool/old.bin"), b"old");
        age(&caches.join("Tool/old.bin"), 40);
        let mut out = Discovery::default();
        let cutoff = days_ago(crate::storage_ledger::now_ms(), 30);
        old_files_per_child(
            RuleId::UserCaches,
            &caches,
            cutoff,
            later(),
            &|_, _| None,
            &mut out,
        );
        fs::write(caches.join("Tool/old.bin"), b"rewritten now").unwrap();
        let removed = remove(&out.candidates[0], &|_| None, &mut || {}, later()).unwrap();
        assert_eq!((removed.files, removed.refused), (0, 1));
        assert!(caches.join("Tool/old.bin").exists());
    }

    #[test]
    fn a_path_through_a_symlink_below_the_root_is_never_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let real = tmp.path().join("real");
        write(&real.join("entry/file"), b"keep");
        fs::create_dir_all(&root).unwrap();
        std::os::unix::fs::symlink(&real, root.join("via")).unwrap();
        let candidate = Candidate {
            rule: RuleId::DerivedData,
            root: root.clone(),
            path: root.join("via/entry"),
            bytes: 4,
            files: 1,
            cutoff_ms: u64::MAX,
            removal: Removal::Entry,
        };
        let removed = remove(&candidate, &|_| None, &mut || {}, later()).unwrap();
        assert_eq!(removed.refused, 1);
        assert!(real.join("entry/file").exists());
        let files = Candidate {
            removal: Removal::Files(vec![root.join("via/entry/file")]),
            path: root.join("via"),
            ..candidate
        };
        let removed = remove(&files, &|_| None, &mut || {}, later()).unwrap();
        assert_eq!(removed.refused, 1);
        assert!(real.join("entry/file").exists());
    }

    #[test]
    fn whole_entries_go_by_shallow_recency_renamed_aside_first() {
        let tmp = tempfile::tempdir().unwrap();
        let derived = tmp.path().join("DerivedData");
        write(&derived.join("Old-abc/Build/x.o"), b"object");
        write(&derived.join("New-def/Build/y.o"), b"object");
        age(&derived.join("Old-abc/Build/x.o"), 20);
        age(&derived.join("Old-abc/Build"), 20);
        age(&derived.join("Old-abc"), 20);
        let mut out = Discovery::default();
        let cutoff = days_ago(crate::storage_ledger::now_ms(), 14);
        whole_entries(
            RuleId::DerivedData,
            &derived,
            std::slice::from_ref(&derived),
            cutoff,
            later(),
            &mut out,
        );
        assert_eq!(out.candidates.len(), 1);
        assert_eq!(out.candidates[0].path, derived.join("Old-abc"));
        let kept = remove(
            &out.candidates[0],
            &|_| Some("changed".into()),
            &mut || {},
            later(),
        )
        .unwrap();
        assert_eq!(kept.refused, 1);
        assert!(derived.join("Old-abc").exists());
        let removed = remove(&out.candidates[0], &|_| None, &mut || {}, later()).unwrap();
        assert!(!removed.interrupted);
        assert!(!derived.join("Old-abc").exists());
        assert!(derived.join("New-def/Build/y.o").exists());
        assert!(
            child_directories(&derived)
                .iter()
                .all(|(name, _)| !name.starts_with(ASIDE_PREFIX))
        );
    }

    #[test]
    fn task_outputs_match_only_the_exact_claude_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let agent = tmp.path().join("claude-501");
        let old = agent.join("-Users-me-repo/0b1c/tasks/abc.output");
        let fresh = agent.join("-Users-me-repo/0b1c/tasks/new.output");
        let in_scratch = agent.join("s/123/scratchpad/proj/tasks/notes.txt");
        let in_aethyme = agent.join("ae501/0b1c/tasks/x.output");
        for path in [&old, &fresh, &in_scratch, &in_aethyme] {
            write(path, b"output");
        }
        for path in [&old, &in_scratch, &in_aethyme] {
            age(path, 10);
        }
        let mut out = Discovery::default();
        let cutoff = days_ago(crate::storage_ledger::now_ms(), 7);
        task_outputs(
            &agent,
            cutoff,
            later(),
            &|name| name == "ae501",
            &|_| None,
            &mut out,
        );
        assert_eq!(out.candidates.len(), 1);
        assert_eq!(out.candidates[0].removal, Removal::Files(vec![old.clone()]));
        remove(&out.candidates[0], &|_| None, &mut || {}, later()).unwrap();
        assert!(!old.exists() && fresh.exists() && in_scratch.exists() && in_aethyme.exists());
        assert!(old.parent().unwrap().exists(), "the tasks directory stays");
    }

    #[test]
    fn walks_stop_at_the_deadline_without_proposing() {
        let tmp = tempfile::tempdir().unwrap();
        let caches = tmp.path().join("Caches");
        write(&caches.join("Tool/old.bin"), b"old");
        age(&caches.join("Tool/old.bin"), 40);
        let mut out = Discovery::default();
        old_files_per_child(
            RuleId::UserCaches,
            &caches,
            u64::MAX,
            Instant::now(),
            &|_, _| None,
            &mut out,
        );
        assert!(out.candidates.is_empty());
        assert!(out.deadline_hit);
        assert_eq!(out.skipped[0].reason, "pass_budget_exhausted");
    }

    #[test]
    fn task_outputs_skip_untrusted_roots_projects_and_sessions() {
        use crate::host_janitor::scratch::untrusted_directory;
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        let tmp = tempfile::tempdir().unwrap();
        let agent = tmp.path().join("claude-501");
        let good = agent.join("-Users-me-good/0b1c/tasks/a.output");
        let shared = agent.join("-Users-me-shared/0b1c/tasks/b.output");
        let victim = tmp.path().join("victim/tasks/c.output");
        for path in [&good, &shared, &victim] {
            write(path, b"output");
            age(path, 10);
        }
        fs::set_permissions(
            agent.join("-Users-me-shared"),
            fs::Permissions::from_mode(0o777),
        )
        .unwrap();
        let linked_session = agent.join("-Users-me-good/linked");
        std::os::unix::fs::symlink(tmp.path().join("victim"), &linked_session).unwrap();
        let cutoff = days_ago(crate::storage_ledger::now_ms(), 7);
        let run = |owner: u32| {
            let mut out = Discovery::default();
            task_outputs(
                &agent,
                cutoff,
                later(),
                &|_| false,
                &|path| untrusted_directory(path, owner),
                &mut out,
            );
            out
        };
        let out = run(me);
        assert_eq!(out.candidates.len(), 1);
        assert_eq!(
            out.candidates[0].removal,
            Removal::Files(vec![good.clone()])
        );
        assert_eq!(out.skipped.len(), 1, "{:?}", out.skipped);
        assert_eq!(out.skipped[0].path, agent.join("-Users-me-shared"));
        assert_eq!(
            out.skipped[0].reason,
            "untrusted_directory (group_or_world_writable)"
        );
        // Another user's root (owner injected): the whole rule is skipped.
        let out = run(me.wrapping_add(1));
        assert!(out.candidates.is_empty());
        assert_eq!(out.skipped.len(), 1);
        assert_eq!(out.skipped[0].reason, "untrusted_directory (foreign_owner)");
        // A linked root: skipped, never followed.
        let linked_root = tmp.path().join("claude-linked");
        std::os::unix::fs::symlink(&agent, &linked_root).unwrap();
        let mut out = Discovery::default();
        task_outputs(
            &linked_root,
            cutoff,
            later(),
            &|_| false,
            &|path| untrusted_directory(path, me),
            &mut out,
        );
        assert!(out.candidates.is_empty());
        assert_eq!(out.skipped[0].reason, "untrusted_directory (symlink)");
        assert!(victim.is_file());
    }

    #[test]
    fn sweep_aside_removes_interrupted_evictions_only() {
        let tmp = tempfile::tempdir().unwrap();
        write(&tmp.path().join(format!("{ASIDE_PREFIX}1-2/x")), b"x");
        write(&tmp.path().join("keep/x"), b"x");
        sweep_aside(tmp.path(), &mut || {}, later());
        assert!(!tmp.path().join(format!("{ASIDE_PREFIX}1-2")).exists());
        assert!(tmp.path().join("keep/x").exists());
    }
}
