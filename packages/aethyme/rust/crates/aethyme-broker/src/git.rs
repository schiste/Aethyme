//! Git service layer: most of the broker's git operations, shelling out to
//! the `git` binary. The measured need appeared
//! (323,258 Git processes in 13 hours on the busiest repository): a few
//! read-only queries are answered in-process by `git_read`, with the program
//! here as their fallback.
//!
//! Operations belong here, where they are tested against real throwaway
//! repositories. It is not the only place git runs: other modules build their
//! own command from `git_command` (the proven binary, hardened when the
//! process asked for it) or a read-only listing command, and a few still
//! spawn `git` by name.

use crate::git_porcelain_probe::{PorcelainProbe, porcelain_probe};
use crate::git_read::{GitRead, ReadKind};
/// For a one-shot command that owns its process; see the module above.
pub use repository_identity_cache::enable as enable_repository_identity_memory;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
#[cfg(unix)]
use std::io::Read;
use std::io::{Seek, SeekFrom, Write};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

mod changes;
mod checkout_state;
mod config_tree;
mod dirtiness;
mod errors;
mod graph_snapshot;
mod history;
mod isolation;
mod listing;
mod merge_simulation;
mod objects;
mod parse;
mod patch_identity;
mod program;
mod push_config;
mod refs;
mod remote_refs;
mod repository;
/// Per-process memory of "which repository is this path in", enabled only by the
/// one-shot CLI: one command asked Git the same two questions 28 times. Every
/// hit re-checks the checkout's `.git` entry, so a removed or replaced checkout
/// asks Git again rather than getting an old answer.
mod repository_identity_cache;
mod rescue;
mod run;
mod snapshot_run;
mod sparse_recovery;
mod spawn;
mod sync;
mod timeouts;
mod tree_hash;
mod worktree_add;
mod worktree_registry;
mod worktree_teardown;

pub(crate) use checkout_state::checked_worktree_git_dir;
#[cfg(test)]
use checkout_state::checkout_worker_default_from_config;
pub use checkout_state::worktree_operation_in_progress;
use checkout_state::{git_config_bool_or_unset, worktree_git_dir};
pub use dirtiness::UncommittedSummary;
pub(crate) use errors::CheckoutDiscoveryFailure;
pub use errors::{GitError, GitTimeoutDetail, GitTimeoutSource};
use errors::{deadline_is_outer, outer_deadline_bounds};
#[cfg(test)]
use errors::{git_subcommand, git_timeout_directory};
#[cfg(test)]
use graph_snapshot::parse_graph_snapshot_inventory;
use graph_snapshot::{
    configure_isolated_graph_git_command, graph_snapshot_error, graph_snapshot_object_format,
    run_isolated_graph_git,
};
pub use history::{CommitShape, LoggedCommit};
use isolation::NO_HOOKS_PATH;
#[cfg(test)]
pub(crate) use isolation::with_hardened_git_for_test;
pub(crate) use isolation::{
    adopt_git_isolation_on_this_thread, current_git_isolation,
    drop_inherited_git_environment_on_this_thread, git_is_hardened,
    graph_verification_environment_refusal, graph_verification_git_guard,
    harden_git_for_this_process, in_process_git_environment_refused, remove_git_environment,
    repository_routing_environment_overridden, session_commit_git_environment_refusal,
};
use isolation::{
    graph_verification_git_enabled, is_git_environment_key, unsafe_graph_git_environment_key,
    unsafe_session_commit_git_environment_key,
};
pub(crate) use listing::{
    GitIgnoredPathEntry, GitIgnoredPathKind, ignored_listing_preflight, readonly_listing_command,
};
use listing::{
    ensure_bounded_git_listing_before, ignored_paths_git_command, validate_relative_git_path,
};
#[cfg(test)]
use listing::{is_broker_protected_ignored_path, parse_ignored_paths_with_cap};
pub use merge_simulation::MergeSimulation;
#[cfg(unix)]
pub(crate) use objects::GitTreeFile;
use parse::{
    changed_path_log_args, is_untracked_status, missing_worktree_path_list, nul_path_list,
    nul_terminated_paths, only_unstaged_tracked_deletions, parse_commit_count,
    parse_index_gitlinks, parse_name_status, parse_nul_paths, parse_nul_paths_strict,
    parse_path_lines, parse_porcelain_entries_z, parse_porcelain_entries_z_with_path_limit,
    parse_symmetric_commit_counts, parse_tree_gitlinks, parse_worktree_porcelain_z,
    strict_git_listing_records, tagged_index_paths, valid_git_object_id,
    valid_tree_entry_mode_type,
};
pub use patch_identity::CherrySide;
use patch_identity::PINNED_DIFF_FORMAT_ARGS;
pub(crate) use patch_identity::PatchIdCache;
#[cfg(test)]
use patch_identity::{PATCH_ID_ARGS, first_parent_patch_id_log_args, patch_id_diff_args};
#[cfg(test)]
use program::BypassedGit;
pub use program::{
    GitOutputTrust, SUBPROCESS_PATH_NOTE_PREFIX, git_output_trust, join_reasons,
    require_fresh_git_probe, sanitized_subprocess_path, subprocess_path_note,
};
use program::{GitProgram, git_program, require_trustworthy_porcelain};
#[cfg(test)]
use program::{confirm_cached_verdict, path_without, resolve_git_program_with};
pub(crate) use program::{
    ensure_fresh_git_verdict, ensure_fresh_git_verdict_io, fresh_git_verdict_or_report,
};
#[cfg(test)]
use push_config::{
    GitConfigEntry, MAX_PUSH_QUERY_CONFIG_ENTRIES, is_repository_context_key,
    parse_bounded_git_config,
};
use push_config::{
    MAX_PUSH_QUERY_CONFIG_BYTES, capture_bounded_git_config, clear_git_repository_context,
    push_query_config,
};
use remote_refs::PUSH_EVIDENCE_REMOTE;
pub use remote_refs::RemoteDefaultBranch;
#[cfg(test)]
use remote_refs::{AdvisoryLine, advisory_line};
#[cfg(test)]
use run::GitBatchInputError;
#[cfg(unix)]
use run::run_git_process_output_in_owned_group;
pub(crate) use run::run_git_process_output_limited;
use run::{
    checked_git_batch_check_input_len, git_batch_check_input, git_batch_input,
    git_batch_input_error, run_git, run_git_bytes, run_git_bytes_with_index_for_tree_hash,
    run_git_bytes_with_stdin, run_git_command, run_git_own_bound, run_git_process_output,
    run_git_with_index, run_git_with_index_for_tree_hash,
};
use snapshot_run::commits_touching_paths_from_log;
pub(crate) use snapshot_run::{SnapshotGitCall, run_snapshot_git, untracked_hash_pathspecs};
#[cfg(test)]
pub(crate) use spawn::git_subcommand_is_read_only;
use spawn::git_subcommand_transfers;
pub(crate) use spawn::{git_command, git_subcommand_key, prepare_git_child_io};
#[cfg(test)]
use timeouts::git_timeout_from;
#[cfg(test)]
pub(crate) use timeouts::{GIT_TIMEOUT_ENV, test_remote_queries};
pub(crate) use timeouts::{
    active_git_deadline, default_git_timeout, git_timeout, git_timeout_generation, limit_git_until,
    with_git_deadline, without_git_deadline,
};
use timeouts::{effective_git_deadline, note_git_timeout, remaining_git_budget};
#[cfg(test)]
pub(crate) use tree_hash::SeedFallback;
#[cfg(test)]
use tree_hash::attributes_convert_content;
pub(crate) use tree_hash::{copy_index_with_its_timestamp, filesystem_keeps_ctime_and_inode};
pub use worktree_registry::{BROKER_WORKTREE_LOCK_REASON, GitWorktreeInfo};
pub(crate) use worktree_registry::{
    WorktreeInventoryRunScope, forget_cached_worktree_registration,
};

static NEXT_PRIVATE_INDEX_ID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// A command-scoped deadline for callers that need a tighter bound than
    /// the general git timeout. Thread-local so one finish cannot shorten a
    /// concurrent operation running in another broker thread.
    static GIT_DEADLINE: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    /// Ignore inherited Git environment and global/system configuration while
    /// synchronously verifying an exact graph snapshot. Thread-local so
    /// concurrent broker operations keep their ordinary Git behavior.
    static GRAPH_VERIFICATION_GIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Counts timed-out Git subprocesses on this thread. Some read helpers
    /// intentionally turn ordinary Git failures into `None`; a caller with a
    /// stronger deadline can use this generation to distinguish a timeout
    /// from an absent ref without changing those best-effort APIs.
    static GIT_TIMEOUT_GENERATION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// Times this thread asked a remote what its branches point at.
    static TEST_REMOTE_QUERIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

thread_local! {
    /// Worktree registrations listed once per run while a
    /// [`WorktreeInventoryRunScope`] is active on this thread, by the
    /// repository root that was asked. `git worktree list` costs seconds per
    /// call once a repository has hundreds of worktrees (17 s with 857), and
    /// the retirement lane asked it once per checkout it judged.
    static WORKTREE_INVENTORY_RUN_CACHE: std::cell::RefCell<
        Option<std::collections::HashMap<PathBuf, Vec<GitWorktreeInfo>>>,
    > = const { std::cell::RefCell::new(None) };
}

const MAX_LITERAL_PATHSPEC_BATCH_BYTES: usize = 64 * 1024;

const MAX_LITERAL_PATHSPEC_BATCH_COUNT: usize = 256;

/// Batch metadata and patch-id output must stay finite even for an unusually
/// large repository. Patch bodies themselves are streamed between Git.
const MAX_GIT_BATCH_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

/// Per-stream cap for private-index tree hashing, whose Git child may invoke
/// repository-configured clean filters.
#[cfg(unix)]
const MAX_WORKING_TREE_HASH_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

const MAX_GIT_BATCH_INPUT_BYTES: usize = 16 * 1024 * 1024;

/// A complete ignored-path census stays finite. Hitting any cap makes the
/// listing unknown; callers must not treat it as an empty or partial result.
const MAX_IGNORED_PATHS_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

const MAX_IGNORED_PATHS_ENTRIES: usize = 16_384;

const MAX_IGNORED_PATH_BYTES: usize = 4_096;

/// A cleanup status snapshot must fit in bounded memory. The path-field count
/// includes the second NUL field emitted for a rename or copy.
pub(crate) const MAX_CLEANUP_STATUS_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

pub(crate) const MAX_CLEANUP_STATUS_PATH_FIELDS: usize = 16_384;

/// Refuse recovery patches larger than this rather than buffering an
/// unbounded diff in memory. The archive source remains untouched on refusal.
const MAX_RECOVERY_PATCH_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

/// A single exact-tree landing search may ask for at most this many objects.
/// The same ceiling is enforced by `objects_at_many` before it allocates input.
pub(crate) const MAX_GIT_BATCH_QUERY_COUNT: usize = 100_000;

static GIT_PROGRAM: OnceLock<GitProgram> = OnceLock::new();

/// Set by commands that can discard work: their Git program is resolved by a
/// probe this process runs, never from the per-user cache.
static FRESH_GIT_PROBE_REQUIRED: AtomicBool = AtomicBool::new(false);

/// The outcome of re-proving a cached verdict, once per process.
static FRESH_GIT_CONFIRMATION: OnceLock<Result<(), String>> = OnceLock::new();

static HARDENED_GIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
thread_local! {
    static HARDENED_GIT_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

thread_local! {
    static DROP_INHERITED_GIT_ENVIRONMENT: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

static TREE_HASH_TRACKED_FILES: AtomicU64 = AtomicU64::new(0);

static TREE_HASH_UNTRACKED_FILES: AtomicU64 = AtomicU64::new(0);

static TREE_HASHES: AtomicU64 = AtomicU64::new(0);

/// The `git` program's answers to the queries `git_read` can also answer
/// in-process: the exact commands the broker ran before, kept as the
/// fallback and as the parity oracle.
pub(crate) struct ProgramRead<'a> {
    pub(crate) root: &'a Path,
}

impl GitRead for ProgramRead<'_> {
    type Error = GitError;

    fn resolve_commit(&self, spec: &str) -> Result<String, GitError> {
        run_git(
            self.root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{spec}^{{commit}}"),
            ],
        )
    }

    fn head_commit(&self) -> Result<String, GitError> {
        run_git(self.root, &["rev-parse", "HEAD"])
    }

    fn commit_tree(&self, spec: &str) -> Result<String, GitError> {
        run_git(self.root, &["rev-parse", &format!("{spec}^{{tree}}")])
    }

    fn is_ancestor(&self, ancestor: &str, descendant: &str) -> Result<bool, GitError> {
        let args = ["merge-base", "--is-ancestor", ancestor, descendant];
        let mut command = git_command();
        command
            .args(args)
            .current_dir(self.root)
            .env("GIT_OPTIONAL_LOCKS", "0");
        let output = run_git_process_output(command, &args, git_timeout())?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(GitError::Git {
                args: args.join(" "),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            }),
        }
    }

    fn symbolic_ref(&self, name: &str) -> Result<Option<String>, GitError> {
        self.repo().symbolic_ref_program(name)
    }

    fn origin_head_default(&self) -> Result<Option<(String, String)>, GitError> {
        self.repo().origin_head_default_program()
    }

    fn config_tree_entries(
        &self,
        commit: &str,
        paths: &[String],
    ) -> Result<BTreeMap<String, String>, GitError> {
        self.repo().config_tree_entries_program(commit, paths)
    }

    fn blob_bytes(&self, object: &str, limit: usize) -> Result<Vec<u8>, GitError> {
        self.repo()
            .run_git_output_limited(&["cat-file", "blob", object], limit)
            .map(|output| output.stdout)
    }

    fn file_at_revision(&self, revision: &str, path: &str) -> Result<Option<String>, GitError> {
        let object = format!("{revision}:{path}");
        match run_git(self.root, &["cat-file", "-e", &object]) {
            Ok(_) => run_git(self.root, &["show", &object]).map(Some),
            Err(GitError::Git { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn path_exists_at(&self, revision: &str, path: &str) -> Result<bool, GitError> {
        let object = format!("{revision}:{path}");
        let output = git_command()
            .args(["cat-file", "-e", &object])
            .current_dir(self.root)
            .output()
            .map_err(|source| GitError::Spawn {
                args: format!("cat-file -e {object}"),
                source,
            })?;
        Ok(output.status.success())
    }
}

/// A handle on one git checkout (the main repository or a linked
/// worktree). Constructed via [`GitRepo::discover`].
pub struct GitRepo {
    /// Top level of *this* checkout.
    root: PathBuf,
}

#[cfg(test)]
mod interrupted_finish_status_tests {
    use super::only_unstaged_tracked_deletions;

    #[test]
    fn interrupted_finish_accepts_only_unstaged_tracked_deletions() {
        let no_ignored = |_: &str| false;
        assert!(only_unstaged_tracked_deletions(
            &[(*b" D", "gone".into())],
            no_ignored
        ));
        assert!(!only_unstaged_tracked_deletions(&[], no_ignored));
        assert!(!only_unstaged_tracked_deletions(
            &[(*b"D ", "staged".into())],
            no_ignored
        ));
        assert!(!only_unstaged_tracked_deletions(
            &[(*b" M", "modified".into())],
            no_ignored
        ));
        assert!(!only_unstaged_tracked_deletions(
            &[(*b"??", "untracked".into())],
            no_ignored
        ));
        assert!(!only_unstaged_tracked_deletions(
            &[(*b"!!", "ignored".into())],
            |_| true
        ));
        assert!(!only_unstaged_tracked_deletions(
            &[(*b"UU", "conflict".into())],
            no_ignored
        ));
        assert!(!only_unstaged_tracked_deletions(
            &[(*b" D", "gone".into()), (*b"??", "untracked".into()),],
            no_ignored
        ));
        assert!(only_unstaged_tracked_deletions(
            &[
                (*b" D", "gone".into()),
                (*b"!!", ".aethyme/generated/experience-status.md".into()),
                (*b"!!", "target/".into()),
            ],
            |path| path.starts_with(".aethyme/generated/") || path == "target/"
        ));
        assert!(!only_unstaged_tracked_deletions(
            &[(*b" D", "gone".into()), (*b"!!", ".env".into()),],
            |path| path == "target/"
        ));
    }
}

/// Test seam: make [`ensure_fresh_git_verdict`] on this thread behave as if the
/// process had resolved Git from the cache, against candidates and a cache file
/// the test controls. The process-wide cache is disabled under test, so without
/// this no test could observe the fresh confirmation running -- or prove that
/// removing a call to it breaks anything.
#[cfg(test)]
pub(crate) mod test_cached_verdict {
    use super::*;
    use std::cell::RefCell;

    struct Seam {
        candidates: Vec<PathBuf>,
        path_env: std::ffi::OsString,
        cache: crate::git_probe_cache::CacheLocation,
        confirmed: Option<Result<(), String>>,
        confirmations: usize,
    }

    thread_local! {
        static SEAM: RefCell<Option<Seam>> = const { RefCell::new(None) };
    }

    /// Run `body` with the seam installed; returns how many fresh
    /// confirmations ran (0 or 1: once per "process") alongside its result.
    pub(crate) fn with<T>(
        candidates: Vec<PathBuf>,
        path_env: &str,
        cache: crate::git_probe_cache::CacheLocation,
        body: impl FnOnce() -> T,
    ) -> (T, usize) {
        SEAM.with(|seam| {
            *seam.borrow_mut() = Some(Seam {
                candidates,
                path_env: path_env.into(),
                cache,
                confirmed: None,
                confirmations: 0,
            });
        });
        let result = body();
        let confirmations = SEAM.with(|seam| {
            seam.borrow_mut()
                .take()
                .map_or(0, |seam| seam.confirmations)
        });
        (result, confirmations)
    }

    pub(super) fn confirm() -> Option<Result<(), String>> {
        SEAM.with(|seam| {
            let mut guard = seam.borrow_mut();
            let seam = guard.as_mut()?;
            if let Some(confirmed) = &seam.confirmed {
                return Some(confirmed.clone());
            }
            let cached = resolve_git_program_with(
                &seam.candidates,
                Some(&seam.path_env),
                &seam.cache,
                false,
                porcelain_probe,
            );
            let result = if cached.verdict_from_cache {
                seam.confirmations += 1;
                let fresh = resolve_git_program_with(
                    &seam.candidates,
                    Some(&seam.path_env),
                    &seam.cache,
                    true,
                    porcelain_probe,
                );
                confirm_cached_verdict(&cached, &fresh)
            } else {
                Ok(())
            };
            seam.confirmed = Some(result.clone());
            Some(result)
        })
    }
}

#[cfg(test)]
mod untracked_hash_pathspec_tests {
    use super::untracked_hash_pathspecs;

    #[test]
    fn accepts_empty_output_and_rejects_malformed_nul_framing() {
        assert_eq!(untracked_hash_pathspecs(b"").unwrap(), Vec::<u8>::new());
        assert!(untracked_hash_pathspecs(b"unterminated").is_err());
        assert!(untracked_hash_pathspecs(b"\0").is_err());
        assert!(untracked_hash_pathspecs(b"one\0\0").is_err());
    }

    #[test]
    fn filters_runtime_paths_and_preserves_literal_non_utf8_names() {
        let output = b".aethyme/run/worker.json\0.aethyme/broker.db-wal\0.aethyme/run\0:(exclude)**.txt\0non-utf8-\xff.txt\0";
        assert_eq!(
            untracked_hash_pathspecs(output).unwrap(),
            b".aethyme/run\0:(exclude)**.txt\0non-utf8-\xff.txt\0"
        );
    }
}

#[cfg(test)]
mod advisory_ref_tests {
    use super::{AdvisoryLine, GitRepo, advisory_line};
    use std::path::Path;
    use std::process::Command;

    fn git(cwd: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    #[test]
    fn only_lines_the_advisory_pattern_alone_could_produce_are_set_aside() {
        let destinations = ["refs/heads/agent/x".to_string()];
        let main = Some("refs/heads/main");
        assert!(matches!(
            advisory_line(main, &destinations, "refs/heads/main"),
            AdvisoryLine::Exact
        ));
        assert!(matches!(
            advisory_line(main, &destinations, "refs/heads/y/refs/heads/main"),
            AdvisoryLine::TailOnly
        ));
        // A line a destination pattern produced keeps its old meaning.
        assert!(matches!(
            advisory_line(main, &destinations, "refs/heads/y/refs/heads/agent/x"),
            AdvisoryLine::NotAdvisory
        ));
        assert!(matches!(
            advisory_line(main, &destinations, "refs/heads/other"),
            AdvisoryLine::NotAdvisory
        ));
        assert!(matches!(
            advisory_line(None, &destinations, "refs/heads/main"),
            AdvisoryLine::NotAdvisory
        ));
    }

    /// The default branch read alongside a push's own refs never changes
    /// their evidence, and a longer ref that merely ends like it is ignored.
    #[test]
    fn the_advisory_ref_rides_the_same_read_without_changing_the_destinations() {
        let root = tempfile::tempdir().unwrap();
        let remote = root.path().join("remote.git");
        let local = root.path().join("local");
        std::fs::create_dir_all(&remote).unwrap();
        std::fs::create_dir_all(&local).unwrap();
        git(&remote, &["init", "--bare", "-q", "-b", "main"]);
        git(&local, &["init", "-q", "-b", "main"]);
        git(&local, &["commit", "-q", "--allow-empty", "-m", "base"]);
        git(
            &local,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git(&local, &["push", "-q", "origin", "main"]);
        let main = git(&local, &["rev-parse", "HEAD"]);
        git(&local, &["commit", "-q", "--allow-empty", "-m", "session"]);
        let session = git(&local, &["rev-parse", "HEAD"]);
        git(&local, &["push", "-q", "origin", "HEAD:refs/heads/agent/x"]);
        git(
            &local,
            &["push", "-q", "origin", "HEAD:refs/heads/y/refs/heads/main"],
        );
        let repo = GitRepo::discover(&local).unwrap();
        let destinations = vec![
            "refs/heads/agent/x".to_string(),
            "refs/heads/agent/missing".to_string(),
        ];

        let plain = repo.remote_ref_oids("origin", &destinations).unwrap();
        let observed = repo
            .remote_ref_oids_with_advisory("origin", &destinations, "refs/heads/main")
            .unwrap();
        assert_eq!(observed.refs, plain);
        assert_eq!(
            plain["refs/heads/agent/x"].as_deref(),
            Some(session.as_str())
        );
        assert_eq!(plain["refs/heads/agent/missing"], None);
        assert_eq!(observed.advisory, Some(Some(main)));

        git(&remote, &["update-ref", "-d", "refs/heads/main"]);
        let observed = repo
            .remote_ref_oids_with_advisory("origin", &destinations, "refs/heads/main")
            .unwrap();
        assert_eq!(observed.refs, plain);
        assert_eq!(observed.advisory, Some(None), "absent, not ambiguous");
    }
}

#[cfg(test)]
mod exact_push_endpoint_config_tests {
    use super::{
        GitConfigEntry, MAX_PUSH_QUERY_CONFIG_BYTES, MAX_PUSH_QUERY_CONFIG_ENTRIES,
        PUSH_EVIDENCE_REMOTE, is_repository_context_key, parse_bounded_git_config,
        push_query_config,
    };

    fn entry(key: &str, value: &str) -> GitConfigEntry {
        GitConfigEntry {
            key: key.into(),
            value: value.into(),
        }
    }

    #[test]
    fn replay_drops_rewrites_and_includes_but_keeps_auth_and_selected_remote_options() {
        let entries = vec![
            entry("url.file:///peer-b.insteadof", "file:///peer-a"),
            entry("url.file:///peer-b.pushinsteadof", "push-peer-a"),
            entry("include.path", "/private/config/auth.inc"),
            entry(
                "includeif.gitdir:/repo/.path",
                "/private/config/conditional.inc",
            ),
            entry("credential.helper", "credential-helper --use-keychain"),
            entry("core.sshcommand", "ssh -F relative-config"),
            entry("core.bare", "false"),
            entry("core.worktree", "/source/repository"),
            entry("core.repositoryformatversion", "1"),
            entry("extensions.objectformat", "sha256"),
            entry(
                "http.https://peer.example/.extraheader",
                "Authorization: secret",
            ),
            entry("remote.publication.url", "push-peer-a"),
            entry("remote.publication.pushurl", "file:///peer-b"),
            entry("remote.publication.uploadpack", "git-upload-pack --strict"),
            entry("remote.publication.proxy", "http://proxy.example"),
            entry("remote.other.uploadpack", "unexpected-helper"),
        ];

        let replay = push_query_config(&entries, "publication", "file:///peer-a").unwrap();
        assert!(!replay.iter().any(|entry| {
            let key = entry.key.to_ascii_lowercase();
            key.starts_with("url.")
                || key == "include.path"
                || (key.starts_with("includeif.") && key.ends_with(".path"))
        }));
        assert!(replay.iter().any(|entry| {
            entry.key == "credential.helper" && entry.value == "credential-helper --use-keychain"
        }));
        assert!(replay.iter().any(|entry| {
            entry.key == "core.sshcommand" && entry.value == "ssh -F relative-config"
        }));
        assert!(
            !replay
                .iter()
                .any(|entry| { is_repository_context_key(&entry.key) })
        );
        assert!(replay.iter().any(|entry| {
            entry.key == "http.https://peer.example/.extraheader"
                && entry.value == "Authorization: secret"
        }));
        assert!(
            replay
                .iter()
                .any(|entry| { entry.key == format!("remote.{PUSH_EVIDENCE_REMOTE}.uploadpack") })
        );
        assert!(
            replay
                .iter()
                .any(|entry| entry.key == format!("remote.{PUSH_EVIDENCE_REMOTE}.proxy"))
        );
        assert_eq!(
            replay
                .iter()
                .filter(|entry| entry.key == format!("remote.{PUSH_EVIDENCE_REMOTE}.url"))
                .map(|entry| entry.value.as_str())
                .collect::<Vec<_>>(),
            vec!["file:///peer-a"]
        );
        assert!(
            !replay
                .iter()
                .any(|entry| entry.value == "unexpected-helper")
        );
        assert!(!replay.iter().any(|entry| {
            entry.key == "remote.publication.url" || entry.key == "remote.publication.pushurl"
        }));
    }

    #[test]
    fn config_capture_refuses_oversize_truncated_valueless_and_non_utf8_data() {
        assert!(parse_bounded_git_config(&vec![b'x'; MAX_PUSH_QUERY_CONFIG_BYTES + 1]).is_err());
        assert!(parse_bounded_git_config(b"core.example\nvalue").is_err());
        assert!(parse_bounded_git_config(b"core.flag\0").is_err());
        assert!(parse_bounded_git_config(b"core.example\n\xff\0").is_err());
        assert_eq!(
            parse_bounded_git_config(b"credential.helper\n\0").unwrap()[0]
                .value
                .as_str(),
            ""
        );

        let mut too_many = Vec::new();
        for _ in 0..=MAX_PUSH_QUERY_CONFIG_ENTRIES {
            too_many.extend_from_slice(b"core.example\nvalue\0");
        }
        assert!(parse_bounded_git_config(&too_many).is_err());
    }

    #[test]
    fn replay_refuses_a_query_config_that_exceeds_the_byte_bound() {
        let oversized = "x".repeat(MAX_PUSH_QUERY_CONFIG_BYTES + 1);
        assert!(push_query_config(&[], "publication", &oversized).is_err());

        let full_capture = vec![entry(
            "core.value",
            &"x".repeat(MAX_PUSH_QUERY_CONFIG_BYTES),
        )];
        assert!(push_query_config(&full_capture, "publication", "x").is_err());

        let full_entry_count = (0..MAX_PUSH_QUERY_CONFIG_ENTRIES)
            .map(|index| entry(&format!("core.option{index}"), "value"))
            .collect::<Vec<_>>();
        assert!(push_query_config(&full_entry_count, "publication", "x").is_err());
    }
}

#[cfg(test)]
mod ignored_path_listing_tests {
    use super::{
        GitError, GitIgnoredPathKind, GitRepo, is_broker_protected_ignored_path,
        parse_ignored_paths_with_cap, run_git_process_output_limited,
    };
    use std::process::Command;
    use std::time::Instant;

    fn git(root: &std::path::Path, args: &[&str]) {
        super::run_isolated_graph_git(root, args)
            .unwrap_or_else(|error| panic!("git {}: {error}", args.join(" ")));
    }

    fn repository() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        git(root.path(), &["init", "-q", "--template=", "-b", "main"]);
        git(root.path(), &["config", "user.name", "Ignored path test"]);
        git(
            root.path(),
            &["config", "user.email", "ignored-path@example.invalid"],
        );
        git(root.path(), &["commit", "--allow-empty", "-qm", "initial"]);
        root
    }

    fn touch(root: &std::path::Path, relative: &str) {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"ignored test data").unwrap();
    }

    #[test]
    fn complete_listing_types_collapsed_directories_and_preserves_files() {
        let root = repository();
        std::fs::write(root.path().join(".gitignore"), "*\n").unwrap();
        git(root.path(), &["add", "-f", ".gitignore"]);
        git(root.path(), &["commit", "-qm", "ignore outputs"]);
        touch(root.path(), "opaque/nested/file.txt");
        touch(root.path(), "standalone");
        touch(root.path(), "newline\nname");
        touch(root.path(), ".aethyme/run/worker.json");

        let repo = GitRepo::discover(root.path()).unwrap();
        let entries = repo
            .ignored_paths_readonly_until(Instant::now() + std::time::Duration::from_secs(5))
            .unwrap();
        let find = |path: &str| entries.iter().find(|entry| entry.relative == path).unwrap();

        assert_eq!(find("opaque").kind, GitIgnoredPathKind::DirectoryRoot);
        assert!(find("opaque").directory_marker);
        assert_eq!(find("standalone").kind, GitIgnoredPathKind::Other);
        assert!(!find("standalone").directory_marker);
        assert_eq!(find("newline\nname").kind, GitIgnoredPathKind::Other);
        assert_eq!(find(".aethyme").kind, GitIgnoredPathKind::Protected);
        assert!(find(".aethyme").directory_marker);
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_git_filename_makes_the_complete_listing_unknown() {
        let root = repository();
        std::fs::write(root.path().join(".gitignore"), "bad-*\n").unwrap();
        git(root.path(), &["add", ".gitignore"]);
        git(root.path(), &["commit", "-qm", "ignore malformed filename"]);
        let Some(_path) =
            aethyme_testkit::filesystem::write_non_utf8_file(root.path(), b"bad-\xff", b"ignored")
                .unwrap()
        else {
            return;
        };

        let repo = GitRepo::discover(root.path()).unwrap();
        assert!(matches!(
            repo.ignored_paths_readonly_until(Instant::now() + std::time::Duration::from_secs(5)),
            Err(GitError::UntrustedOutput { .. })
        ));
    }

    #[test]
    fn directory_with_a_tracked_child_is_not_a_collapsed_candidate() {
        let root = repository();
        std::fs::write(root.path().join(".gitignore"), "mixed/*\n").unwrap();
        git(root.path(), &["add", ".gitignore"]);
        git(root.path(), &["commit", "-qm", "ignore mixed output"]);
        std::fs::create_dir_all(root.path().join("mixed")).unwrap();
        touch(root.path(), "mixed/tracked.txt");
        touch(root.path(), "mixed/ignored.txt");
        git(root.path(), &["add", "-f", "mixed/tracked.txt"]);
        git(root.path(), &["commit", "-qm", "tracked child"]);

        let repo = GitRepo::discover(root.path()).unwrap();
        let entries = repo
            .ignored_paths_readonly_until(Instant::now() + std::time::Duration::from_secs(5))
            .unwrap();
        assert!(!entries.iter().any(|entry| {
            entry.relative == "mixed" && entry.kind == GitIgnoredPathKind::DirectoryRoot
        }));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_listing_is_never_a_directory_candidate() {
        let root = repository();
        std::fs::write(root.path().join(".gitignore"), "linked\n").unwrap();
        std::os::unix::fs::symlink(
            root.path().join("missing-target"),
            root.path().join("linked"),
        )
        .unwrap();
        let repo = GitRepo::discover(root.path()).unwrap();
        let entries = repo
            .ignored_paths_readonly_until(Instant::now() + std::time::Duration::from_secs(5))
            .unwrap();
        let linked = entries
            .iter()
            .find(|entry| entry.relative == "linked")
            .unwrap();
        assert_eq!(linked.kind, GitIgnoredPathKind::Other);
        assert!(!linked.directory_marker);
    }

    #[test]
    fn broker_roots_and_their_runtime_ancestors_are_protected() {
        for path in [
            ".git",
            ".git/worktrees/session",
            ".jj",
            ".aethyme",
            ".aethyme/run/worker.json",
            ".aethyme/locks/cleanup.lock",
        ] {
            assert!(is_broker_protected_ignored_path(path), "{path}");
        }
        assert!(!is_broker_protected_ignored_path("cache/output"));
    }

    #[test]
    fn ignored_path_count_cap_is_checked_before_decoding_paths() {
        let mut output = Vec::new();
        for _ in 0..=super::MAX_IGNORED_PATHS_ENTRIES {
            output.extend_from_slice(b"x\0");
        }
        output.extend_from_slice(b"invalid-\xff\0");

        let error = parse_ignored_paths_with_cap(
            &output,
            &["ls-files", "--ignored", "-z"],
            super::MAX_IGNORED_PATHS_ENTRIES,
        )
        .unwrap_err();
        assert!(
            matches!(error, GitError::UntrustedOutput { ref detail } if detail.contains("more than")),
            "{error}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn expired_listing_deadline_fails_before_spawning_and_output_cap_is_unknown() {
        let temp = tempfile::tempdir().unwrap();
        let marker = temp.path().join("should-not-run");
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "touch \"$1\"", "test"]).arg(&marker);
        assert!(matches!(
            run_git_process_output_limited(&mut command, &["test deadline"], Instant::now(), 8,),
            Err(GitError::TimedOut { .. })
        ));
        assert!(!marker.exists());

        let mut command = Command::new("/bin/sh");
        command.args(["-c", "printf 1234567890"]);
        assert!(matches!(
            run_git_process_output_limited(
                &mut command,
                &["test output cap"],
                Instant::now() + std::time::Duration::from_secs(2),
                4,
            ),
            Err(GitError::UntrustedOutput { .. })
        ));
    }
}

#[cfg(test)]
mod commit_count_tests {
    use super::{GitError, GitRepo, parse_commit_count, parse_symmetric_commit_counts, run_git};

    #[test]
    fn unknown_count_output_never_becomes_zero() {
        for invalid in [
            "",
            " ",
            "-1",
            "+1",
            "zero",
            "0\nextra",
            "0 1",
            "18446744073709551616",
        ] {
            assert!(
                matches!(
                    parse_commit_count::<u64>(invalid),
                    Err(GitError::UntrustedOutput { .. })
                ),
                "accepted {invalid:?}"
            );
        }
        assert_eq!(parse_commit_count::<u64>("0\n").unwrap(), 0);
        assert_eq!(parse_commit_count::<u64>("12").unwrap(), 12);
        assert_eq!(
            parse_commit_count::<u64>("18446744073709551615").unwrap(),
            u64::MAX
        );
        assert!(parse_commit_count::<u8>("256").is_err());
    }

    #[test]
    fn symmetric_counts_reject_invalid_output() {
        assert_eq!(parse_symmetric_commit_counts("2\t3\n").unwrap(), (2, 3));
        for invalid in [
            "",
            "1",
            "1 2",
            "1\t2\t3",
            "-1\t2",
            "1\t2\nextra",
            "18446744073709551616\t1",
        ] {
            assert!(
                parse_symmetric_commit_counts(invalid).is_err(),
                "accepted {invalid:?}"
            );
        }
    }

    #[test]
    fn real_git_count_readers_preserve_zero_and_nonzero() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        run_git(root, &["init", "-q", "-b", "main"]).unwrap();
        run_git(
            root,
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "--allow-empty",
                "-qm",
                "base",
            ],
        )
        .unwrap();
        let base = run_git(root, &["rev-parse", "HEAD"]).unwrap();
        run_git(root, &["update-ref", "refs/remotes/origin/main", &base]).unwrap();
        let repo = GitRepo::at_known_root(root);
        assert_eq!(repo.commits_not_on_any_remote().unwrap(), 0);
        assert_eq!(repo.unmerged_commit_count(&base).unwrap(), 0);
        assert_eq!(repo.commit_count_between(&base, "HEAD").unwrap(), 0);
        assert_eq!(repo.patch_unique_commit_count(&base, "HEAD").unwrap(), 0);
        std::fs::write(root.join("change.txt"), "new content\n").unwrap();
        run_git(root, &["add", "change.txt"]).unwrap();
        run_git(
            root,
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-qm",
                "change",
            ],
        )
        .unwrap();
        assert_eq!(repo.commits_not_on_any_remote().unwrap(), 1);
        assert_eq!(repo.unmerged_commit_count(&base).unwrap(), 1);
        assert_eq!(repo.commit_count_between(&base, "HEAD").unwrap(), 1);
        assert_eq!(repo.symmetric_commit_counts(&base, "HEAD").unwrap(), (0, 1));
        assert_eq!(repo.symmetric_commit_counts("HEAD", &base).unwrap(), (1, 0));
        assert_eq!(repo.symmetric_commit_counts(&base, &base).unwrap(), (0, 0));
        assert_eq!(repo.patch_unique_commit_count(&base, "HEAD").unwrap(), 1);
        run_git(root, &["switch", "-q", "--detach", &base]).unwrap();
        run_git(
            root,
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "--allow-empty",
                "-qm",
                "other",
            ],
        )
        .unwrap();
        assert_eq!(
            repo.symmetric_commit_counts("HEAD", "main").unwrap(),
            (1, 1)
        );
    }
}

#[cfg(test)]
mod worktree_porcelain_tests {
    use super::{GitError, parse_worktree_porcelain_z};
    use std::path::PathBuf;

    #[test]
    fn parses_paths_and_registration_states_from_nul_records() {
        let output = concat!(
            "worktree /repo/main\0HEAD aaa\0branch refs/heads/main\0\0",
            "worktree /repo/path with spaces\tand\nnewline\0HEAD bbb\0detached\0",
            "locked keep for review\0prunable missing gitdir\0\0",
            "worktree /repo/bare\0bare\0\0",
        );
        let entries = parse_worktree_porcelain_z(output.as_bytes()).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].path, PathBuf::from("/repo/main"));
        assert_eq!(entries[0].branch.as_deref(), Some("refs/heads/main"));
        assert!(!entries[0].detached);
        assert_eq!(
            entries[1].path,
            PathBuf::from("/repo/path with spaces\tand\nnewline")
        );
        assert!(entries[1].detached);
        assert!(entries[1].locked);
        assert_eq!(entries[1].lock_reason.as_deref(), Some("keep for review"));
        assert!(entries[1].prunable);
        assert_eq!(
            entries[1].prunable_reason.as_deref(),
            Some("missing gitdir")
        );
        assert!(entries[2].bare);
    }

    #[cfg(unix)]
    #[test]
    fn preserves_non_utf8_worktree_paths() {
        use std::os::unix::ffi::OsStrExt;

        let entries = parse_worktree_porcelain_z(b"worktree /repo/bad-\xff\0bare\0\0").unwrap();
        assert_eq!(entries[0].path.as_os_str().as_bytes(), b"/repo/bad-\xff");
    }

    #[test]
    fn malformed_and_empty_inventory_fail_closed() {
        assert!(matches!(
            parse_worktree_porcelain_z(b"HEAD abc\0\0"),
            Err(GitError::WorktreeListParse { .. })
        ));
        assert!(matches!(
            parse_worktree_porcelain_z(b""),
            Err(GitError::WorktreeListParse { .. })
        ));
    }
}

#[cfg(test)]
mod path_line_tests {
    use super::parse_path_lines;

    #[test]
    fn real_paths_survive_including_spaces_and_quoted_forms() {
        let out = "src/auth.py\npath with spaces.md\n\"caf\\303\\251.rs\"\nsrc/-leading-dash.rs\n";
        assert_eq!(
            parse_path_lines(out),
            vec![
                "src/auth.py",
                "path with spaces.md",
                "\"caf\\303\\251.rs\"",
                "src/-leading-dash.rs"
            ]
        );
    }

    #[test]
    fn shim_section_headers_are_not_paths() {
        // The observed decoration: a section header prepended to a dirty
        // diff listing. Parsed naively it became an implicit lease every
        // dirty session held, warning all session pairs against each other.
        let out = "--- Changes ---\nsrc/auth.py\n";
        assert_eq!(parse_path_lines(out), vec!["src/auth.py"]);
    }

    #[test]
    fn diff_rendering_artifacts_and_status_decorations_are_discarded() {
        let out =
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n---\nok \u{2713}\n\u{2713}\n\nx\n";
        assert_eq!(parse_path_lines(out), vec!["x"]);
    }
}

#[cfg(test)]
mod porcelain_tests {
    use super::{parse_porcelain_entries_z, parse_porcelain_entries_z_with_path_limit};

    #[test]
    fn nul_status_preserves_literal_whitespace_quotes_and_arrows() {
        let out = b" M leading space \0?? quote\"name\0A  tab\tand\nnewline -> name\0";
        let entries = parse_porcelain_entries_z(out).unwrap();
        assert_eq!(
            entries,
            vec![
                (*b" M", "leading space ".into()),
                (*b"??", "quote\"name".into()),
                (*b"A ", "tab\tand\nnewline -> name".into()),
            ]
        );
        assert!(parse_porcelain_entries_z(b"").unwrap().is_empty());
    }

    #[test]
    fn nul_status_rejects_malformed_decorated_and_non_utf8_output() {
        for out in [
            b"ok \xe2\x9c\x93\n".as_slice(),
            b"?? no terminator",
            b"?? \0",
            b"?? bad-\xff\0",
            b"  fake\0",
            b"?? good\0trailing\0",
        ] {
            assert!(parse_porcelain_entries_z(out).is_err(), "{out:?}");
        }
    }

    #[test]
    fn nul_renames_keep_destination_and_consume_exactly_one_source() {
        assert_eq!(
            parse_porcelain_entries_z(b"R  new -> name\0old\nname\0?? later\0").unwrap(),
            vec![(*b"R ", "new -> name".into()), (*b"??", "later".into())]
        );
        assert!(parse_porcelain_entries_z(b"R  new\0").is_err());
        assert!(parse_porcelain_entries_z(b"R  new\0\0").is_err());
    }

    #[test]
    fn bounded_nul_status_counts_both_rename_path_fields() {
        let out = b"R  new -> name\0old\nname\0?? later\0";
        assert!(parse_porcelain_entries_z_with_path_limit(out, 2).is_err());
        assert_eq!(
            parse_porcelain_entries_z_with_path_limit(out, 3).unwrap(),
            vec![(*b"R ", "new -> name".into()), (*b"??", "later".into())]
        );
    }
}

#[cfg(test)]
mod bounded_cleanup_status_tests {
    use super::{GitError, GitRepo};
    use std::path::Path;
    use std::process::Command;
    use std::time::{Duration, Instant};

    fn git(root: &Path, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(unix)]
    #[test]
    fn bounded_status_preserves_unix_literal_names_and_refuses_partial_results() {
        let root = tempfile::tempdir().unwrap();
        git(root.path(), &["init", "-q", "-b", "main"]);
        std::fs::write(root.path().join("tracked.txt"), "base\n").unwrap();
        git(root.path(), &["add", "tracked.txt"]);
        git(root.path(), &["commit", "-qm", "initial"]);
        std::fs::write(root.path().join("line\nbreak"), "one").unwrap();
        std::fs::write(root.path().join("quote\"and->arrow"), "two").unwrap();
        let repo = GitRepo::discover(root.path()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);

        let (dirty, untracked) = repo
            .dirty_and_untracked_paths_until_with_limits(deadline, 4096, 8)
            .unwrap();
        assert_eq!(dirty.len(), 2);
        assert_eq!(untracked.len(), 2);
        assert!(untracked.contains(&"line\nbreak".to_owned()));
        assert!(untracked.contains(&"quote\"and->arrow".to_owned()));

        let byte_error = repo
            .dirty_and_untracked_paths_until_with_limits(deadline, 1, 8)
            .unwrap_err();
        assert!(matches!(byte_error, GitError::UntrustedOutput { .. }));

        let path_error = repo
            .dirty_and_untracked_paths_until_with_limits(deadline, 4096, 1)
            .unwrap_err();
        assert!(matches!(path_error, GitError::UntrustedOutput { .. }));
    }

    #[test]
    fn bounded_status_refuses_partial_results_on_all_platforms() {
        let root = tempfile::tempdir().unwrap();
        git(root.path(), &["init", "-q", "-b", "main"]);
        std::fs::write(root.path().join("tracked.txt"), "base\n").unwrap();
        git(root.path(), &["add", "tracked.txt"]);
        git(root.path(), &["commit", "-qm", "initial"]);
        std::fs::write(root.path().join("tracked.txt"), "changed\n").unwrap();
        std::fs::write(root.path().join("untracked.txt"), "untracked").unwrap();

        let repo = GitRepo::discover(root.path()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        let byte_error = repo
            .dirty_and_untracked_paths_until_with_limits(deadline, 1, 8)
            .unwrap_err();
        assert!(matches!(byte_error, GitError::UntrustedOutput { .. }));
        let path_error = repo
            .dirty_and_untracked_paths_until_with_limits(deadline, 4096, 1)
            .unwrap_err();
        assert!(matches!(path_error, GitError::UntrustedOutput { .. }));
    }

    #[test]
    fn bounded_finish_status_keeps_matching_ignored_paths_in_its_proof() {
        let root = tempfile::tempdir().unwrap();
        git(root.path(), &["init", "-q", "-b", "main"]);
        std::fs::write(
            root.path().join(".gitignore"),
            "/opaque-cache/\n/private.dat\n",
        )
        .unwrap();
        std::fs::write(root.path().join("tracked.txt"), "base\n").unwrap();
        git(root.path(), &["add", "tracked.txt", ".gitignore"]);
        git(root.path(), &["commit", "-qm", "initial"]);
        std::fs::create_dir_all(root.path().join("opaque-cache")).unwrap();
        std::fs::write(root.path().join("opaque-cache/output"), "discardable").unwrap();
        std::fs::remove_file(root.path().join("tracked.txt")).unwrap();

        let repo = GitRepo::discover(root.path()).unwrap();
        let policy = crate::AutoCleanupPolicy {
            regenerable: vec!["opaque-cache".into()],
            ..Default::default()
        };
        let deadline = Instant::now() + Duration::from_secs(15);
        assert!(
            repo.has_only_unstaged_tracked_deletions_until_with_limits(&policy, deadline, 4096, 8)
                .unwrap()
        );

        let path_error = repo
            .has_only_unstaged_tracked_deletions_until_with_limits(&policy, deadline, 4096, 1)
            .unwrap_err();
        assert!(matches!(path_error, GitError::UntrustedOutput { .. }));

        std::fs::write(root.path().join("private.dat"), "preserve").unwrap();
        assert!(
            !repo
                .has_only_unstaged_tracked_deletions_until_with_limits(&policy, deadline, 4096, 8)
                .unwrap()
        );
    }
}

#[cfg(test)]
mod gitlink_census_tests {
    use super::{GitError, GitRepo, parse_index_gitlinks, parse_tree_gitlinks};
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn git(root: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .expect("run git fixture command");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn init_repo(root: &Path) {
        std::fs::create_dir_all(root).unwrap();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["config", "user.name", "test"]);
        git(root, &["config", "user.email", "test@example.invalid"]);
    }

    #[test]
    fn checked_default_observation_matches_the_fetched_tip_and_refuses_broken_defaults() {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path();
        init_repo(root);
        git(root, &["commit", "--allow-empty", "-qm", "initial"]);
        let repo = GitRepo::discover(root).unwrap();
        let first = repo.head_commit().unwrap();
        git(root, &["remote", "add", "origin", "."]);
        git(root, &["config", "branch.main.remote", "origin"]);
        git(root, &["config", "branch.main.merge", "refs/heads/main"]);
        git(root, &["update-ref", "refs/remotes/origin/main", &first]);
        assert_eq!(
            repo.upstream_default_checked().unwrap(),
            repo.upstream_default()
        );

        git(
            root,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        git(root, &["commit", "--allow-empty", "-qm", "updated"]);
        let second = repo.head_commit().unwrap();
        git(root, &["update-ref", "refs/remotes/origin/main", &second]);
        assert_eq!(
            repo.upstream_default_checked().unwrap(),
            Some(("origin/main".to_string(), second))
        );

        git(root, &["update-ref", "-d", "refs/remotes/origin/main"]);
        assert!(repo.upstream_default_checked().is_err());
        git(
            root,
            &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
        );
        git(root, &["update-ref", "refs/remotes/origin/HEAD", &first]);
        assert!(repo.upstream_default_checked().is_err());
    }

    fn submodule_fixture() -> (tempfile::TempDir, GitRepo, PathBuf) {
        let owner = tempfile::tempdir().unwrap();
        let source = owner.path().join("submodule-source");
        let repository = owner.path().join("superproject");
        init_repo(&source);
        std::fs::write(source.join("tracked.txt"), "initial\n").unwrap();
        git(&source, &["add", "tracked.txt"]);
        git(&source, &["commit", "-qm", "submodule initial"]);

        init_repo(&repository);
        std::fs::write(repository.join("README.md"), "fixture\n").unwrap();
        git(&repository, &["add", "README.md"]);
        git(&repository, &["commit", "-qm", "superproject initial"]);
        let source_path = source.to_str().unwrap();
        git(
            &repository,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "--quiet",
                source_path,
                "sub",
            ],
        );
        git(
            &repository,
            &["config", "-f", ".gitmodules", "submodule.sub.ignore", "all"],
        );
        git(&repository, &["add", "-A"]);
        git(&repository, &["commit", "-qm", "add submodule"]);
        git(&repository, &["config", "diff.ignoreSubmodules", "all"]);
        git(&repository, &["config", "submodule.sub.ignore", "all"]);

        let checkout = GitRepo::discover(&repository).unwrap();
        (owner, checkout, repository.join("sub"))
    }

    #[test]
    fn gitlink_census_parsers_are_strict_and_preserve_newline_paths_and_conflict_stages() {
        let oid = "a".repeat(40);
        let mut tree = format!("160000 commit {oid}\tsub\nmodule\0").into_bytes();
        tree.extend_from_slice(format!("100644 blob {oid}\tregular.txt\0").as_bytes());
        assert_eq!(
            parse_tree_gitlinks(&tree, &["ls-tree"]).unwrap(),
            vec!["sub\nmodule".to_owned()]
        );

        let index = format!(
            "160000 {oid} 1\tconflicted-submodule\0\
             160000 {oid} 2\tconflicted-submodule\0\
             160000 {oid} 3\tconflicted-submodule\0\
             100644 {oid} 0\tregular.txt\0"
        );
        assert_eq!(
            parse_index_gitlinks(index.as_bytes(), &["ls-files"]).unwrap(),
            vec![
                "conflicted-submodule".to_owned(),
                "conflicted-submodule".to_owned(),
                "conflicted-submodule".to_owned()
            ]
        );
    }

    #[test]
    fn malformed_gitlink_census_output_fails_closed() {
        let oid = "a".repeat(40);
        let mut invalid_tree_path = format!("160000 commit {oid}\tbad-").into_bytes();
        invalid_tree_path.extend_from_slice(&[0xff, 0]);
        for out in [
            format!("160000 commit {oid}\tsub").into_bytes(),
            format!("160000 blob {oid}\tsub\0").into_bytes(),
            format!("100644 tree {oid}\tregular.txt\0").into_bytes(),
            format!("020000 blob {oid}\tunknown-mode\0").into_bytes(),
            invalid_tree_path,
        ] {
            assert!(parse_tree_gitlinks(&out, &["ls-tree"]).is_err(), "{out:?}");
        }
        let mut invalid_index_path = format!("160000 {oid} 1\tbad-").into_bytes();
        invalid_index_path.extend_from_slice(&[0xff, 0]);
        for out in [
            format!("160000 {oid} 4\tsub\0").into_bytes(),
            format!("040000 {oid} 0\tdirectory\0").into_bytes(),
            format!("160000 {oid} 2\tsub").into_bytes(),
            invalid_index_path,
        ] {
            assert!(
                parse_index_gitlinks(&out, &["ls-files"]).is_err(),
                "{out:?}"
            );
        }
        assert!(parse_tree_gitlinks(b"", &["ls-tree"]).unwrap().is_empty());
        assert!(parse_index_gitlinks(b"", &["ls-files"]).unwrap().is_empty());
    }

    #[test]
    fn gitlink_census_covers_head_and_index_and_detects_retained_module_metadata() {
        let (_owner, checkout, submodule) = submodule_fixture();
        assert_eq!(checkout.tracked_submodule_paths().unwrap(), vec!["sub"]);
        assert!(checkout.has_submodule_git_metadata().unwrap());

        let oid = git(&submodule, &["rev-parse", "HEAD"]);
        let cacheinfo = format!("160000,{oid},staged-submodule");
        git(
            checkout.root(),
            &["update-index", "--add", "--cacheinfo", &cacheinfo],
        );
        assert_eq!(
            checkout.tracked_submodule_paths().unwrap(),
            vec!["staged-submodule", "sub"]
        );
        git(
            checkout.root(),
            &["update-index", "--force-remove", "staged-submodule"],
        );

        git(checkout.root(), &["rm", "-f", "--", "sub"]);
        git(checkout.root(), &["commit", "-qm", "remove submodule"]);
        assert!(checkout.tracked_submodule_paths().unwrap().is_empty());
        assert!(checkout.has_submodule_git_metadata().unwrap());
    }

    /// JJ marks every new file intent-to-add in a colocated checkout's index.
    #[test]
    fn an_intent_to_add_file_is_untracked_and_stays_out_of_the_recovery_patches() {
        let (_owner, checkout, _submodule) = submodule_fixture();
        std::fs::write(checkout.root().join("new.txt"), "unique\n").unwrap();
        git(checkout.root(), &["add", "--intent-to-add", "new.txt"]);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        assert_eq!(checkout.untracked_paths().unwrap(), ["new.txt"]);
        assert_eq!(
            checkout.dirty_and_untracked_paths().unwrap(),
            (vec!["new.txt".to_string()], vec!["new.txt".to_string()])
        );
        assert_eq!(
            checkout
                .untracked_paths_until_with_limits(deadline, 4096, 8)
                .unwrap(),
            ["new.txt"]
        );
        for cached in [true, false] {
            assert!(checkout.recovery_patch(cached).unwrap().is_empty());
        }
    }

    #[test]
    fn git_status_and_recovery_patch_include_gitlink_changes_under_ignore_all_config() {
        let (_owner, checkout, submodule) = submodule_fixture();
        let initial_oid = git(&submodule, &["rev-parse", "HEAD"]);
        std::fs::write(submodule.join("tracked.txt"), "second commit\n").unwrap();
        git(&submodule, &["add", "tracked.txt"]);
        git(&submodule, &["commit", "-qm", "second submodule commit"]);
        let changed_oid = git(&submodule, &["rev-parse", "HEAD"]);
        assert!(
            checkout
                .dirty_paths()
                .unwrap()
                .iter()
                .any(|path| path == "sub")
        );
        let pointer_patch = String::from_utf8(checkout.recovery_patch(false).unwrap()).unwrap();
        assert!(
            pointer_patch.contains(&format!("Subproject commit {initial_oid}")),
            "{pointer_patch}"
        );
        assert!(
            pointer_patch.contains(&format!("Subproject commit {changed_oid}")),
            "{pointer_patch}"
        );

        git(&submodule, &["checkout", "--detach", &initial_oid]);
        std::fs::write(submodule.join("tracked.txt"), "modified\n").unwrap();
        assert!(
            checkout
                .dirty_paths()
                .unwrap()
                .iter()
                .any(|path| path == "sub")
        );
        git(&submodule, &["checkout", "--", "tracked.txt"]);
        std::fs::write(submodule.join("untracked.txt"), "untracked\n").unwrap();
        assert!(
            checkout
                .dirty_paths()
                .unwrap()
                .iter()
                .any(|path| path == "sub")
        );
    }

    #[test]
    fn staged_gitlink_patch_overrides_ignore_all_config() {
        let owner = tempfile::tempdir().unwrap();
        let source = owner.path().join("object-source");
        let repository = owner.path().join("superproject");
        init_repo(&source);
        std::fs::write(source.join("commit.txt"), "object source\n").unwrap();
        git(&source, &["add", "commit.txt"]);
        git(&source, &["commit", "-qm", "object source"]);
        let initial_oid = git(&source, &["rev-parse", "HEAD"]);
        std::fs::write(source.join("commit.txt"), "second object source\n").unwrap();
        git(&source, &["add", "commit.txt"]);
        git(&source, &["commit", "-qm", "second object source"]);
        let changed_oid = git(&source, &["rev-parse", "HEAD"]);

        init_repo(&repository);
        std::fs::write(repository.join("README.md"), "fixture\n").unwrap();
        git(&repository, &["add", "README.md"]);
        git(&repository, &["commit", "-qm", "superproject initial"]);
        let cacheinfo = format!("160000,{initial_oid},sub");
        git(
            &repository,
            &["update-index", "--add", "--cacheinfo", &cacheinfo],
        );
        git(&repository, &["commit", "-qm", "initial gitlink"]);
        git(&repository, &["config", "diff.ignoreSubmodules", "all"]);
        let changed_cacheinfo = format!("160000,{changed_oid},sub");
        git(
            &repository,
            &["update-index", "--cacheinfo", &changed_cacheinfo],
        );

        let checkout = GitRepo::discover(&repository).unwrap();
        let patch = String::from_utf8(checkout.recovery_patch(true).unwrap()).unwrap();
        assert!(
            patch.contains(&format!("Subproject commit {initial_oid}")),
            "{patch}"
        );
        assert!(
            patch.contains(&format!("Subproject commit {changed_oid}")),
            "{patch}"
        );
    }

    #[test]
    fn recovery_patch_output_limit_accepts_boundary_and_refuses_truncation() {
        let owner = tempfile::tempdir().unwrap();
        let repository = owner.path().join("repository");
        init_repo(&repository);
        std::fs::write(repository.join("tracked.txt"), "initial\n").unwrap();
        git(&repository, &["add", "tracked.txt"]);
        git(&repository, &["commit", "-qm", "initial"]);
        std::fs::write(repository.join("tracked.txt"), "changed\n").unwrap();

        let checkout = GitRepo::discover(&repository).unwrap();
        let patch = checkout.recovery_patch(false).unwrap();
        assert!(!patch.is_empty());
        assert_eq!(
            checkout
                .recovery_patch_with_output_limit(false, patch.len())
                .unwrap(),
            patch
        );

        let error = checkout
            .recovery_patch_with_output_limit(false, patch.len() - 1)
            .unwrap_err();
        assert!(
            matches!(&error, GitError::UntrustedOutput { .. }),
            "{error}"
        );
        assert!(error.to_string().contains("output limit"), "{error}");
    }
}

#[cfg(test)]
mod nul_path_tests {
    use super::parse_nul_paths;

    #[test]
    fn nul_separated_paths_round_trip() {
        let out = "src/a.rs\0dir with space/b.rs\0c.rs\0";
        assert_eq!(
            parse_nul_paths(out),
            vec!["src/a.rs", "dir with space/b.rs", "c.rs"]
        );
    }

    #[test]
    fn shim_decorations_never_become_paths() {
        // Observed 2026-07-17: a PATH shim wrapped `diff --name-only`
        // output in a "--- Changes ---" header and blank lines, which the
        // old line-based parse recorded as leases. In -z output such
        // decorations carry newlines; every chunk containing one is
        // rejected rather than risking a phantom path.
        let out = "--- Changes ---\nsrc/a.rs\0src/b.rs\0src/c.rs\n\u{1f4ca} 3 files\0";
        assert_eq!(parse_nul_paths(out), vec!["src/b.rs"]);
    }

    #[test]
    fn empty_output_yields_no_paths() {
        assert!(parse_nul_paths("").is_empty());
        assert!(parse_nul_paths("\0\0").is_empty());
    }
}

#[cfg(all(test, unix))]
mod ignored_paths_readonly_tests {
    use super::{GitError, GitRepo};
    use std::process::Command;

    fn ignored_repo() -> (tempfile::TempDir, GitRepo) {
        let root = tempfile::tempdir().expect("temporary repository");
        let output = Command::new("git")
            .args(["init", "-q"])
            .current_dir(root.path())
            .output()
            .expect("git init");
        assert!(
            output.status.success(),
            "git init failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        std::fs::write(root.path().join(".gitignore"), "ignored-*\n").expect("write ignore rules");
        let repo = GitRepo::discover(root.path()).expect("discover repository");
        (root, repo)
    }

    #[test]
    fn ignored_listing_collapses_directories_and_keeps_standalone_files() {
        let (root, repo) = ignored_repo();
        std::fs::write(root.path().join("ignored-file"), "data").unwrap();
        std::fs::create_dir(root.path().join("ignored-dir")).unwrap();
        std::fs::write(root.path().join("ignored-dir/nested"), "data").unwrap();

        let mut paths = repo.ignored_paths_readonly().unwrap();
        paths.sort();
        assert_eq!(paths, vec!["ignored-dir/", "ignored-file"]);
    }

    #[test]
    fn newline_in_ignored_standalone_path_is_preserved() {
        let (root, repo) = ignored_repo();
        std::fs::write(root.path().join("ignored-line\nbreak"), "data").unwrap();

        assert_eq!(
            repo.ignored_paths_readonly().unwrap(),
            vec!["ignored-line\nbreak"]
        );
    }

    #[test]
    fn non_utf8_ignored_standalone_path_fails_closed() {
        let (root, repo) = ignored_repo();
        let Some(_path) =
            aethyme_testkit::filesystem::write_non_utf8_file(root.path(), b"ignored-\xff", b"data")
                .unwrap()
        else {
            return;
        };

        let error = repo.ignored_paths_readonly().unwrap_err();
        assert!(matches!(error, GitError::UntrustedOutput { .. }), "{error}");
    }
}

#[cfg(test)]
mod strict_nul_path_tests {
    use super::{GitError, parse_nul_paths_strict};

    #[test]
    fn strict_nul_paths_preserve_newlines_and_reject_malformed_or_non_utf8() {
        let args = ["diff", "--name-only", "-z"];
        assert_eq!(
            parse_nul_paths_strict(b"tracked\nname\0plain.txt\0", &args).unwrap(),
            vec!["tracked\nname", "plain.txt"]
        );
        assert!(matches!(
            parse_nul_paths_strict(b"invalid-\xffname\0", &args),
            Err(GitError::UntrustedOutput { .. })
        ));
        for malformed in [&b"unterminated"[..], &b"path\0\0"[..]] {
            assert!(matches!(
                parse_nul_paths_strict(malformed, &args),
                Err(GitError::UntrustedOutput { .. })
            ));
        }
        assert!(parse_nul_paths_strict(b"", &args).unwrap().is_empty());
    }
}

/// The probe that decides whether this machine's `git` may be believed (#176).
///
/// Every test here wraps a git the probe has already accepted, so the
/// assertions are about the wrapper rather than about the machine. On a
/// machine where every candidate is wrapped there is nothing honest to wrap,
/// and the tests say so instead of failing.
#[cfg(test)]
mod git_program_tests {
    use super::*;

    fn trustworthy_git() -> Option<PathBuf> {
        match git_output_trust() {
            GitOutputTrust::Undecorated { resolved, .. } => Some(resolved.clone()),
            _ => None,
        }
    }

    /// Write a `git`-named wrapper that forwards to `real`, optionally
    /// printing the decoration observed in the wild.
    fn wrapper(dir: &Path, real: &Path, decorate: bool) -> PathBuf {
        let path = dir.join("git");
        let tail = if decorate {
            // Exactly what the observed wrapper emits: six bytes and no
            // trailing newline, so `trim_end` on the captured output is no
            // defence against it.
            "printf 'ok \\342\\234\\223'\n"
        } else {
            ""
        };
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\n\"{}\" \"$@\"\nstatus=$?\n{tail}exit $status\n",
                real.display()
            ),
        )
        .expect("write wrapper");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                .expect("chmod wrapper");
        }
        path
    }

    /// `porcelain_probe` on a wrapper this test just wrote. On Linux a sibling
    /// test that forks while the wrapper's write handle is still open holds
    /// that descriptor until its child execs, and executing the wrapper in
    /// that window fails with ETXTBSY ("Text file busy"). That is a property
    /// of the test harness, not of the probe, so retry only that error.
    fn probe(path: &Path) -> PorcelainProbe {
        let mut attempts = 0;
        loop {
            let result = porcelain_probe(path);
            let busy = matches!(
                &result,
                PorcelainProbe::Unusable { reason } if reason.contains("Text file busy")
            );
            attempts += 1;
            if !busy || attempts >= 50 {
                return result;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// A wrapper that prints only git's own bytes and lies in its exit code:
    /// `git diff --quiet` always succeeds. This is #178's wrapper reduced to
    /// the one behaviour that matters, and it is exactly what a probe reading
    /// stdout cannot see.
    fn quiet_rewriting_wrapper(dir: &Path, real: &Path) -> PathBuf {
        let path = dir.join("git");
        std::fs::write(
            &path,
            format!(
                r#"#!/bin/sh
"{}" "$@"
status=$?
for arg in "$@"; do
    if [ "$arg" = "--quiet" ]; then exit 0; fi
done
exit $status
"#,
                real.display()
            ),
        )
        .expect("write wrapper");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                .expect("chmod wrapper");
        }
        path
    }

    /// A wrapper is not itself the problem — plenty of machines route git
    /// through one legitimately. Rejecting on shape rather than on behaviour
    /// would make the refusal fire where nothing is wrong.
    #[test]
    fn a_wrapper_that_forwards_faithfully_is_accepted() {
        let Some(real) = trustworthy_git() else {
            eprintln!("every git on PATH is wrapped; nothing honest to wrap");
            return;
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let path = wrapper(dir.path(), &real, false);
        assert_eq!(probe(&path), PorcelainProbe::Undecorated);
    }

    /// The #176 wrapper: six bytes on a clean repository, which made every
    /// worktree on the machine read dirty and permanently ineligible for
    /// cleanup.
    #[test]
    fn a_wrapper_that_decorates_porcelain_is_caught() {
        let Some(real) = trustworthy_git() else {
            eprintln!("every git on PATH is wrapped; nothing honest to wrap");
            return;
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let path = wrapper(dir.path(), &real, true);
        assert_eq!(
            probe(&path),
            PorcelainProbe::Decorated { bytes: 6 },
            "`ok \u{2713}\\n` is six bytes, and none of them are a porcelain entry"
        );
    }

    /// The gap #178 found: every byte this wrapper prints is git's own, so
    /// the emptiness check accepts it, and `diff --quiet` still always
    /// succeeds. `paths_equal` read that status as proof that differing
    /// content was identical -- the sole automatic evidence an unattended
    /// cleanup discards local work on.
    #[test]
    fn a_wrapper_that_rewrites_an_exit_code_is_caught_despite_printing_nothing() {
        let Some(real) = trustworthy_git() else {
            eprintln!("every git on PATH is wrapped; nothing honest to wrap");
            return;
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let path = quiet_rewriting_wrapper(dir.path(), &real);
        match probe(&path) {
            PorcelainProbe::StatusRewritten { detail } => assert!(
                detail.contains("where git exits 1"),
                "the rejection should name the direction that costs work: {detail}"
            ),
            other => panic!("a rewritten exit code should be refused, got {other:?}"),
        }
    }

    /// The complement, and the reason the probe checks both directions: a
    /// wrapper forcing `--quiet` to *fail* would make every comparison read
    /// "differs", which is merely conservative. Refusing it anyway keeps the
    /// probe a statement about honesty rather than about which way the lie
    /// happens to lean.
    #[test]
    fn the_probe_asks_about_an_unmodified_file_too() {
        let Some(real) = trustworthy_git() else {
            eprintln!("every git on PATH is wrapped; nothing honest to wrap");
            return;
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("git");
        std::fs::write(
            &path,
            format!(
                r#"#!/bin/sh
"{}" "$@"
status=$?
for arg in "$@"; do
    if [ "$arg" = "--quiet" ]; then exit 1; fi
done
exit $status
"#,
                real.display()
            ),
        )
        .expect("write wrapper");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                .expect("chmod wrapper");
        }
        match probe(&path) {
            PorcelainProbe::StatusRewritten { detail } => assert!(
                detail.contains("where git exits 0"),
                "the unmodified case should be the one that fired: {detail}"
            ),
            other => panic!("a rewritten exit code should be refused, got {other:?}"),
        }
    }

    /// Write a `git`-named shim whose body is `script`, with `{real}`
    /// replaced by the honest binary. The two tests below differ only in a
    /// few lines of shell, so the file-writing half is not worth repeating.
    fn shim(dir: &Path, real: &Path, script: &str) -> PathBuf {
        let path = dir.join("git");
        std::fs::write(&path, script.replace("{real}", &real.display().to_string()))
            .expect("write shim");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                .expect("chmod shim");
        }
        path
    }

    /// The gap #179's review found, and the narrowest wrapper that exploits
    /// it: honest `status`, honest exit codes, honest everything the probe
    /// asked about before this commit -- and stdout discarded for
    /// `diff --name-only` alone. That is the one command `paths_equal`
    /// actually reads, and empty output is what it takes for proof that two
    /// commits agree. Filed `Undecorated`, this binary makes every comparison
    /// answer "identical", which is the sole automatic evidence for
    /// classifying a promotion `SupersededUpstream` and discarding local work.
    #[test]
    fn a_wrapper_that_empties_name_only_is_caught_though_every_exit_code_is_honest() {
        let Some(real) = trustworthy_git() else {
            eprintln!("every git on PATH is wrapped; nothing honest to wrap");
            return;
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let path = shim(
            dir.path(),
            &real,
            r#"#!/bin/sh
for arg in "$@"; do
    if [ "$arg" = "--name-only" ]; then
        "{real}" "$@" >/dev/null
        exit $?
    fi
done
exec "{real}" "$@"
"#,
        );
        match probe(&path) {
            PorcelainProbe::StatusRewritten { detail } => assert!(
                detail.contains("look identical"),
                "the rejection should name the consequence, not just the bytes: {detail}"
            ),
            other => panic!("an emptied --name-only should be refused, got {other:?}"),
        }
    }

    /// Printing on `--quiet` is decoration even though the exit code is
    /// right, and it reaches further than a wrong answer: before this commit
    /// the probe ran `diff --quiet` with `status()`, handing the child the
    /// broker's own stdout, so these bytes landed ahead of the JSON of
    /// whichever `aethyme ... --json` ran first. `Decorated` and not
    /// `Unusable` -- the binary works, it lies.
    #[test]
    fn a_wrapper_that_prints_while_being_quiet_is_decoration_not_breakage() {
        let Some(real) = trustworthy_git() else {
            eprintln!("every git on PATH is wrapped; nothing honest to wrap");
            return;
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let path = shim(
            dir.path(),
            &real,
            r#"#!/bin/sh
"{real}" "$@"
status=$?
for arg in "$@"; do
    if [ "$arg" = "--quiet" ]; then printf 'ok'; fi
done
exit $status
"#,
        );
        assert_eq!(
            probe(&path),
            PorcelainProbe::Decorated { bytes: 2 },
            "a --quiet that writes two bytes to the broker's stdout is not quiet"
        );
    }

    /// A candidate that cannot run proves nothing about wrappers, and only
    /// `Decorated` makes the dirtiness predicates refuse. Conflating the two
    /// would turn a stale PATH entry into a broker that will not judge any
    /// checkout on the machine.
    #[test]
    fn a_candidate_that_cannot_run_is_unusable_rather_than_decorated() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("not-a-real-git");
        assert!(matches!(
            porcelain_probe(&missing),
            PorcelainProbe::Unusable { .. }
        ));
    }
}

/// `paths_equal` is the predicate #178 was about: the only automatic evidence
/// for calling a promoted entry superseded, read by an unattended cleanup.
#[cfg(test)]
mod paths_equal_tests {
    use super::*;

    fn run(root: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(root)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.test")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.test")
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// Two commits, one path changed between them, one untouched. The
    /// untouched path must read equal and the changed one must not -- the
    /// answer this function got wrong on a wrapped machine, in the direction
    /// that discards work.
    #[test]
    fn a_changed_path_is_not_equal_and_an_untouched_one_is() {
        if !matches!(git_output_trust(), GitOutputTrust::Undecorated { .. }) {
            eprintln!("no honest git on PATH; the predicate refuses by design");
            return;
        }
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        run(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("changed.txt"), "one\n").expect("write");
        std::fs::write(root.join("stable.txt"), "same\n").expect("write");
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "first"]);
        std::fs::write(root.join("changed.txt"), "two\n").expect("write");
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "second"]);

        let repo = GitRepo::discover(root).expect("discover");
        assert!(
            !repo
                .paths_equal("HEAD~1", "HEAD", &["changed.txt".to_string()])
                .expect("compare"),
            "a path with different content is not equal"
        );
        assert!(
            repo.paths_equal("HEAD~1", "HEAD", &["stable.txt".to_string()])
                .expect("compare"),
            "a path neither commit touched is equal"
        );
    }

    /// No paths is not evidence of anything, and the caller asking about none
    /// is asking a vacuous question. Answering `true` keeps the classifier's
    /// "every changed path matches upstream" reading correct for an entry that
    /// changed nothing; it is never reached with a real candidate's file list.
    #[test]
    fn an_empty_path_list_is_equal_without_running_git() {
        let repo = GitRepo {
            root: PathBuf::from("/nonexistent-on-purpose"),
        };
        assert!(repo.paths_equal("a", "b", &[]).expect("compare"));
    }
}

/// The PATH the broker hands a subprocess, as opposed to the git it runs
/// itself. Separate from `paths_equal_tests` because the subject is different:
/// those cover what this crate does with git output, these cover what a gate
/// resolves when it goes looking for tools on its own.
#[cfg(test)]
mod subprocess_path_tests {
    use super::*;

    /// #177: the probe finds an honest git, but a gate resolves its own tools
    /// through PATH and meets the wrapper anyway.
    ///
    /// The directory is dropped, not the single binary -- a shim directory
    /// that rewrites `git` is the same directory that rewrites `cargo`, and
    /// PATH has no finer unit than a directory to remove.
    #[test]
    fn a_dishonest_git_s_directory_is_dropped_from_a_subprocess_path() {
        let mut remove = std::collections::BTreeSet::new();
        remove.insert(PathBuf::from("/opt/shims"));
        let inherited = std::env::join_paths(["/opt/shims", "/usr/local/bin", "/usr/bin"]).unwrap();

        let sanitized = path_without(&inherited, &remove).expect("PATH stays joinable");

        let kept: Vec<PathBuf> = std::env::split_paths(&sanitized).collect();
        assert_eq!(
            kept,
            vec![PathBuf::from("/usr/local/bin"), PathBuf::from("/usr/bin")],
            "the shim directory must be gone and the order of the rest preserved"
        );
    }

    /// The control for the test above: filtering must be driven by the probe's
    /// verdict, never by the name of a directory. A build that starts removing
    /// plausible-looking entries would break machines where nothing is wrong.
    #[test]
    fn nothing_is_dropped_when_the_probe_condemned_nothing() {
        let remove = std::collections::BTreeSet::new();
        let inherited = std::env::join_paths(["/opt/shims", "/usr/local/bin", "/usr/bin"]).unwrap();

        let sanitized = path_without(&inherited, &remove).unwrap();

        assert_eq!(
            sanitized, inherited,
            "an unproven PATH is returned untouched"
        );
    }

    /// A stale PATH entry that could not be executed is not evidence of a
    /// wrapper, and its directory may hold the only copy of something the gate
    /// needs. Only `dishonest` candidates may cost a directory.
    #[test]
    fn an_unusable_candidate_is_reported_but_never_removed() {
        let bypassed = vec![
            BypassedGit {
                path: PathBuf::from("/stale/bin/git"),
                reason: "/stale/bin/git: no such file or directory".into(),
                dishonest: false,
            },
            BypassedGit {
                path: PathBuf::from("/opt/shims/git"),
                reason: "/opt/shims/git emitted 6 bytes of porcelain".into(),
                dishonest: true,
            },
        ];

        let remove: std::collections::BTreeSet<PathBuf> = bypassed
            .iter()
            .filter(|entry| entry.dishonest)
            .filter_map(|entry| entry.path.parent().map(Path::to_path_buf))
            .collect();

        assert_eq!(
            remove,
            std::collections::BTreeSet::from([PathBuf::from("/opt/shims")])
        );
        assert!(
            join_reasons(&bypassed).contains("/stale/bin/git"),
            "the operator still hears about it, it just does not cost a directory"
        );
    }

    /// The note is what makes a past verdict attributable, so it may never be
    /// empty -- including in the case where nothing was changed, which is
    /// precisely the case that would otherwise be indistinguishable from a
    /// gate that ran before this existed.
    #[test]
    fn the_subprocess_note_always_names_the_trust_state() {
        let note = subprocess_path_note();
        assert!(note.starts_with(SUBPROCESS_PATH_NOTE_PREFIX), "{note}");
        assert!(note.ends_with('\n'), "{note}");
    }
}

/// Combined ownership queries must preserve checkout context.
#[cfg(test)]
mod worktree_common_dir_tests {
    use super::*;

    #[test]
    fn combined_common_dir_matches_discovery_for_main_nested_and_linked_worktrees() {
        let fixture = tempfile::tempdir().unwrap();
        let main = fixture.path().join("main ' checkout");
        let linked = fixture.path().join("linked ' checkout");
        std::fs::create_dir(&main).unwrap();
        run_git(&main, &["init", "-q", "-b", "main"]).unwrap();
        run_git(
            &main,
            &[
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
                "commit",
                "--allow-empty",
                "-qm",
                "initial",
            ],
        )
        .unwrap();
        run_git(
            &main,
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "worktree",
                "add",
                "-q",
                "-b",
                "agent/linked",
                linked.to_str().unwrap(),
            ],
        )
        .unwrap();
        let nested = main.join("nested");
        let linked_nested = linked.join("nested");
        std::fs::create_dir(&nested).unwrap();
        std::fs::create_dir(&linked_nested).unwrap();
        let expected = GitRepo::discover(&main).unwrap().git_common_dir().unwrap();
        for path in [&main, &nested, &linked, &linked_nested] {
            assert_eq!(GitRepo::worktree_common_dir(path).unwrap(), expected);
            assert_eq!(
                GitRepo::worktree_common_dir(path).unwrap(),
                GitRepo::discover(path).unwrap().git_common_dir().unwrap(),
            );
        }
    }

    #[test]
    fn combined_common_dir_refuses_bare_repositories_and_non_repositories() {
        let fixture = tempfile::tempdir().unwrap();
        assert!(GitRepo::worktree_common_dir(fixture.path()).is_err());
        run_git(fixture.path(), &["init", "--bare", "-q"]).unwrap();
        // A common directory alone cannot establish a checkout: bare Git
        // repositories answer that query successfully too.
        assert!(run_git(fixture.path(), &["rev-parse", "--git-common-dir"]).is_ok());
        assert!(GitRepo::discover(fixture.path()).is_err());
        assert!(GitRepo::worktree_common_dir(fixture.path()).is_err());
    }

    #[test]
    fn combined_common_dir_uses_one_git_query() {
        const ROOT: &str = "AETHYME_COMMON_DIR_QUERY_TEST_ROOT";
        const TEST: &str = "git::worktree_common_dir_tests::combined_common_dir_uses_one_git_query";
        if let Some(root) = std::env::var_os(ROOT) {
            let root = PathBuf::from(root);
            assert_eq!(
                GitRepo::worktree_common_dir(&root).unwrap(),
                root.join(".git").canonicalize().unwrap(),
            );
            return;
        }
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("checkout");
        let home = fixture.path().join("home");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&home).unwrap();
        run_git(&root, &["init", "-q", "-b", "main"]).unwrap();
        let global_config = fixture.path().join("empty-git-config");
        std::fs::write(&global_config, "").unwrap();
        let trace = fixture.path().join("trace.jsonl");
        let mut child = Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", TEST, "--nocapture"]);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                child.env_remove(key);
            }
        }
        let output = child
            .env(ROOT, &root)
            .env("HOME", &home)
            .env("GIT_CONFIG_GLOBAL", &global_config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TRACE2_EVENT", &trace)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let events = std::fs::read_to_string(trace).unwrap();
        let queries: Vec<Vec<String>> = events
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .filter(|event| event["event"] == "start")
            .filter_map(|event| {
                let args: Vec<String> = event["argv"]
                    .as_array()?
                    .iter()
                    .map(|arg| arg.as_str().unwrap().to_owned())
                    .collect();
                (args.get(1).map(String::as_str) == Some("rev-parse")).then_some(args)
            })
            .collect();
        assert_eq!(
            queries.len(),
            1,
            "ownership lookup must use one Git query: {queries:?}"
        );
        assert_eq!(
            &queries[0][1..],
            &["rev-parse", "--is-inside-work-tree", "--git-common-dir"]
        );
    }

    #[test]
    fn a_repeated_ownership_lookup_is_answered_without_git_until_the_checkout_changes() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        run_git(&root, &["init", "-q", "-b", "main"]).unwrap();
        let root = root.canonicalize().unwrap();
        let common = root.join(".git");
        let recorder = crate::phase_telemetry::Recorder::default();
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let counts = || {
            let (_, counts) = recorder.totals();
            (
                counts
                    .get("worktree_common_dir_probe")
                    .copied()
                    .unwrap_or(0),
                counts
                    .get("worktree_common_dir_remembered")
                    .copied()
                    .unwrap_or(0),
            )
        };

        assert_eq!(GitRepo::worktree_common_dir(&root).unwrap(), common);
        assert_eq!(GitRepo::worktree_common_dir(&root).unwrap(), common);
        assert_eq!(
            counts(),
            (2, 0),
            "the memory is off unless a command enables it"
        );

        repository_identity_cache::ENABLED_ON_THIS_THREAD.with(|enabled| enabled.set(true));
        assert_eq!(GitRepo::worktree_common_dir(&root).unwrap(), common);
        assert_eq!(GitRepo::worktree_common_dir(&root).unwrap(), common);
        assert_eq!(counts(), (3, 1), "the second lookup needs no Git");

        let expired = with_git_deadline(Duration::ZERO, || GitRepo::worktree_common_dir(&root));
        assert!(
            matches!(expired, Err(GitError::TimedOut { .. })),
            "an expired deadline is not answered from memory: {expired:?}"
        );

        // A checkout replaced by something else must be asked about again.
        std::fs::remove_dir_all(&common).unwrap();
        std::fs::write(&common, "gitdir: /nonexistent\n").unwrap();
        assert!(GitRepo::worktree_common_dir(&root).is_err());
        repository_identity_cache::ENABLED_ON_THIS_THREAD.with(|enabled| enabled.set(false));
    }

    #[test]
    fn a_linked_worktree_is_answered_from_its_registration_unless_it_is_damaged() {
        let fixture = tempfile::tempdir().unwrap();
        let main = fixture.path().join("main");
        let linked = fixture.path().join("linked");
        std::fs::create_dir(&main).unwrap();
        run_git(&main, &["init", "-q", "-b", "main"]).unwrap();
        run_git(
            &main,
            &[
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
                "commit",
                "--allow-empty",
                "-qm",
                "initial",
            ],
        )
        .unwrap();
        run_git(
            &main,
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "worktree",
                "add",
                "-q",
                "-b",
                "agent/linked",
                linked.to_str().unwrap(),
            ],
        )
        .unwrap();
        let expected = GitRepo::discover(&main).unwrap().git_common_dir().unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let count = |name: &str| recorder.totals().1.get(name).copied().unwrap_or(0);

        assert_eq!(GitRepo::worktree_common_dir(&linked).unwrap(), expected);
        assert_eq!(count("worktree_common_dir_registered"), 1);
        assert_eq!(count("worktree_common_dir_probe"), 0, "no Git was needed");

        // Jujutsu and newer Git can record both sides as relative pointers.
        let admin = expected.join("worktrees").join("linked");
        std::fs::write(
            linked.join(".git"),
            "gitdir: ../main/.git/worktrees/linked\n",
        )
        .unwrap();
        std::fs::write(admin.join("gitdir"), "../../../../linked/.git\n").unwrap();
        assert_eq!(
            GitRepo::registered_worktree_common_dir(&linked),
            Some(expected.clone())
        );
        let root = GitRepo::discover(&main).unwrap();
        assert_eq!(root.registration_lock_reason(&linked), Ok(None));
        std::fs::write(admin.join("locked"), "fixture owner\n").unwrap();
        assert_eq!(
            root.registration_lock_reason(&linked),
            Ok(Some("fixture owner".into()))
        );

        // The main checkout and a path inside the worktree have no
        // registration of their own, so Git answers.
        assert_eq!(GitRepo::worktree_common_dir(&main).unwrap(), expected);
        let nested = linked.join("nested");
        std::fs::create_dir(&nested).unwrap();
        assert_eq!(GitRepo::worktree_common_dir(&nested).unwrap(), expected);
        assert_eq!(count("worktree_common_dir_probe"), 2);

        // A registration that no longer points back at this checkout is not
        // believed: the moved copy is put to Git.
        let moved = fixture.path().join("moved");
        std::fs::rename(&linked, &moved).unwrap();
        let registered = count("worktree_common_dir_registered");
        let _ = GitRepo::worktree_common_dir(&moved);
        assert_eq!(count("worktree_common_dir_registered"), registered);
        assert_eq!(count("worktree_common_dir_probe"), 3);

        // Nor is one whose Git directory has been removed.
        std::fs::rename(&moved, &linked).unwrap();
        let admin = expected.join("worktrees").join("linked");
        std::fs::remove_dir_all(&admin).unwrap();
        assert!(GitRepo::worktree_common_dir(&linked).is_err());
        assert_eq!(count("worktree_common_dir_registered"), registered);
    }

    #[test]
    fn a_remembered_registration_is_not_reread_until_its_git_file_changes() {
        let fixture = tempfile::tempdir().unwrap();
        let main = fixture.path().join("main");
        let linked = fixture.path().join("linked");
        let moved = fixture.path().join("moved");
        std::fs::create_dir(&main).unwrap();
        run_git(&main, &["init", "-q", "-b", "main"]).unwrap();
        run_git(
            &main,
            &[
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
                "commit",
                "--allow-empty",
                "-qm",
                "initial",
            ],
        )
        .unwrap();
        run_git(
            &main,
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "worktree",
                "add",
                "-q",
                "-b",
                "agent/linked",
                linked.to_str().unwrap(),
            ],
        )
        .unwrap();
        let expected = GitRepo::discover(&main).unwrap().git_common_dir().unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let count = |name: &str| recorder.totals().1.get(name).copied().unwrap_or(0);
        repository_identity_cache::ENABLED_ON_THIS_THREAD.with(|enabled| enabled.set(true));

        assert_eq!(GitRepo::worktree_common_dir(&linked).unwrap(), expected);
        assert_eq!(GitRepo::worktree_common_dir(&linked).unwrap(), expected);
        assert_eq!(count("worktree_common_dir_registered"), 1);
        assert_eq!(
            count("worktree_common_dir_remembered"),
            1,
            "the second lookup reuses the registration's answer"
        );
        assert_eq!(count("worktree_common_dir_probe"), 0, "no Git was needed");

        // A checkout moved away has no `.git` entry at the remembered path.
        std::fs::rename(&linked, &moved).unwrap();
        assert!(GitRepo::worktree_common_dir(&linked).is_err());
        assert_eq!(count("worktree_common_dir_remembered"), 1);
        assert_eq!(count("worktree_common_dir_registered"), 1);
        std::fs::rename(&moved, &linked).unwrap();

        // A re-pointed `.git` file (longer, so a different entry) is not
        // answered from memory, and its broken registration goes to Git.
        let pointer = std::fs::read_to_string(linked.join(".git")).unwrap();
        let re_pointed = format!("{}-re-pointed\n", pointer.trim_end());
        std::fs::write(linked.join(".git"), re_pointed).unwrap();
        assert!(GitRepo::worktree_common_dir(&linked).is_err());
        assert_eq!(count("worktree_common_dir_remembered"), 1);
        assert_eq!(count("worktree_common_dir_registered"), 1);
        repository_identity_cache::ENABLED_ON_THIS_THREAD.with(|enabled| enabled.set(false));
    }

    #[test]
    fn combined_common_dir_preserves_expired_deadlines() {
        let fixture = tempfile::tempdir().unwrap();
        let result = with_git_deadline(Duration::ZERO, || {
            GitRepo::worktree_common_dir(fixture.path())
        });
        assert!(
            matches!(result, Err(GitError::TimedOut { ref args, .. })
                if args == "rev-parse --is-inside-work-tree --git-common-dir"),
            "an unavailable ownership inspection must remain unavailable: {result:?}",
        );
    }

    /// Every directory the filesystem answer claims is checked against Git
    /// itself, and the shapes it must leave to Git are shown to be left.
    #[cfg(unix)]
    #[test]
    fn a_certain_discovery_failure_is_one_git_also_reports() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        if GitRepo::discover(&root).is_ok() {
            // The temporary directory sits inside some checkout, so nothing
            // under it is outside every repository.
            return;
        }
        let main = root.join("main");
        let pool = root.join("pool");
        let linked = pool.join("linked");
        std::fs::create_dir_all(&main).unwrap();
        std::fs::create_dir_all(&pool).unwrap();
        run_git(&main, &["init", "-q", "-b", "main"]).unwrap();
        run_git(
            &main,
            &[
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
                "commit",
                "--allow-empty",
                "-qm",
                "initial",
            ],
        )
        .unwrap();
        run_git(
            &main,
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "worktree",
                "add",
                "-q",
                "-b",
                "agent/linked",
                linked.to_str().unwrap(),
            ],
        )
        .unwrap();
        let expected = GitRepo::discover(&main).unwrap().git_common_dir().unwrap();

        // A retired or stripped checkout: a pool directory with no `.git`.
        let stripped = pool.join("stripped");
        std::fs::create_dir(&stripped).unwrap();
        std::fs::write(stripped.join("left-behind.txt"), "kept\n").unwrap();
        // Pointers whose Git directory was removed, absolute and relative.
        let dangling = pool.join("dangling");
        std::fs::create_dir(&dangling).unwrap();
        std::fs::write(
            dangling.join(".git"),
            format!(
                "gitdir: {}\n",
                expected.join("worktrees/dangling").display()
            ),
        )
        .unwrap();
        let dangling_relative = pool.join("dangling-relative");
        std::fs::create_dir(&dangling_relative).unwrap();
        std::fs::write(
            dangling_relative.join(".git"),
            "gitdir: ../missing/.git/worktrees/dangling-relative\n",
        )
        .unwrap();

        let certain = [
            (&stripped, CheckoutDiscoveryFailure::NoGitEntry),
            (&dangling, CheckoutDiscoveryFailure::DanglingPointer),
            (
                &dangling_relative,
                CheckoutDiscoveryFailure::DanglingPointer,
            ),
        ];
        for (path, failure) in certain {
            assert_eq!(
                GitRepo::checkout_discovery_certainly_fails(path),
                Some(failure),
                "{}",
                path.display()
            );
            assert!(
                GitRepo::worktree_common_dir(path).is_err(),
                "Git must agree that {} holds no checkout",
                path.display()
            );
        }

        // A checkout, and directories inside one, are Git's to answer: the
        // nested ones have no `.git` of their own but are inside a checkout.
        let main_nested = main.join("nested");
        let linked_nested = linked.join("nested");
        let legacy_pool_child = main.join(".aethyme/worktrees/stripped");
        std::fs::create_dir_all(&main_nested).unwrap();
        std::fs::create_dir_all(&linked_nested).unwrap();
        std::fs::create_dir_all(&legacy_pool_child).unwrap();
        for path in [
            &main,
            &main_nested,
            &linked,
            &linked_nested,
            &legacy_pool_child,
        ] {
            assert_eq!(
                GitRepo::checkout_discovery_certainly_fails(path),
                None,
                "{}",
                path.display()
            );
            assert_eq!(GitRepo::worktree_common_dir(path).unwrap(), expected);
        }

        // Shapes Git might read otherwise are left to it as well.
        let bare = root.join("bare");
        std::fs::create_dir(&bare).unwrap();
        run_git(&bare, &["init", "--bare", "-q"]).unwrap();
        let padded = pool.join("padded");
        std::fs::create_dir(&padded).unwrap();
        std::fs::write(padded.join(".git"), "gitdir:  /missing/worktrees/padded\n").unwrap();
        let unprefixed = pool.join("unprefixed");
        std::fs::create_dir(&unprefixed).unwrap();
        std::fs::write(unprefixed.join(".git"), "/missing/worktrees/unprefixed\n").unwrap();
        let symlinked = pool.join("symlinked");
        std::fs::create_dir(&symlinked).unwrap();
        std::os::unix::fs::symlink(dangling.join(".git"), symlinked.join(".git")).unwrap();
        for path in [&bare, &padded, &unprefixed, &symlinked] {
            assert_eq!(
                GitRepo::checkout_discovery_certainly_fails(path),
                None,
                "{}",
                path.display()
            );
        }

        // An expired deadline must still reach Git and read as a timeout.
        assert_eq!(
            with_git_deadline(Duration::ZERO, || {
                GitRepo::checkout_discovery_certainly_fails(&stripped)
            }),
            None
        );
    }
}

/// #219: a git that never returns must become an error, not a hang.
#[cfg(test)]
mod timeout_tests {
    use super::*;

    #[test]
    fn checked_ignore_distinguishes_not_ignored_from_git_failure() {
        let tmp = tempfile::tempdir().unwrap();
        run_git(tmp.path(), &["init", "-q"]).unwrap();
        std::fs::write(tmp.path().join(".gitignore"), "target/\n").unwrap();
        std::fs::create_dir(tmp.path().join("target")).unwrap();
        let repo = GitRepo::discover(tmp.path()).unwrap();

        assert!(repo.path_is_ignored_checked("target").unwrap());
        assert!(!repo.path_is_ignored_checked("src").unwrap());

        let _deadline = limit_git_until(Instant::now() - Duration::from_millis(1));
        assert!(matches!(
            repo.path_is_ignored_checked("target"),
            Err(GitError::TimedOut { .. })
        ));
    }

    #[test]
    fn bounded_merge_simulations_preserve_clean_and_conflicting_results() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        run_git(root, &["init", "-q"]).unwrap();
        run_git(root, &["config", "user.name", "fixture"]).unwrap();
        run_git(root, &["config", "user.email", "fixture@example.invalid"]).unwrap();
        std::fs::write(root.join("file.txt"), "base\n").unwrap();
        run_git(root, &["add", "file.txt"]).unwrap();
        run_git(root, &["commit", "-qm", "base"]).unwrap();
        let repo = GitRepo::discover(root).unwrap();
        let base = repo.head_commit().unwrap();
        std::fs::write(root.join("file.txt"), "left\n").unwrap();
        run_git(root, &["commit", "-qam", "left"]).unwrap();
        let left = repo.head_commit().unwrap();
        run_git(root, &["checkout", "--detach", &base]).unwrap();
        std::fs::write(root.join("file.txt"), "right\n").unwrap();
        run_git(root, &["commit", "-qam", "right"]).unwrap();
        let right = repo.head_commit().unwrap();

        assert!(
            repo.merge_tree_simulate(&base, &left)
                .unwrap()
                .conflicts
                .is_empty()
        );
        assert!(
            repo.merge_tree_with_base(&base, &base, &left)
                .unwrap()
                .conflicts
                .is_empty()
        );
        for result in [
            repo.merge_tree_simulate(&left, &right),
            repo.merge_tree_with_base(&base, &left, &right),
        ] {
            let result = result.expect("Git exit 1 is a conflict result, not a command failure");
            assert_eq!(result.conflicts, vec!["file.txt"]);
            assert!(!result.tree.is_empty());
        }
        assert_eq!(
            repo.head_commit().unwrap(),
            right,
            "simulation must not move HEAD"
        );
    }

    #[test]
    fn merge_simulations_refuse_an_expired_inspection_before_starting_git() {
        let fixture = tempfile::tempdir().unwrap();
        run_git(fixture.path(), &["init", "-q"]).unwrap();
        let repo = GitRepo::discover(fixture.path()).unwrap();
        // Invalid revisions distinguish a spawned Git error from the typed
        // deadline refusal without sleeps or a timing-sensitive assertion.
        let _deadline = limit_git_until(Instant::now() - Duration::from_secs(1));
        for result in [
            repo.merge_tree_simulate("missing-base", "missing-head"),
            repo.merge_tree_with_base("missing-base", "missing-current", "missing-incoming"),
        ] {
            assert!(
                matches!(result, Err(GitError::TimedOut { ref args, .. }) if args.starts_with("merge-tree --write-tree")),
                "an expired inspection must not run a merge simulation: {result:?}"
            );
        }
    }

    #[test]
    fn discovery_preserves_an_expired_deadline_instead_of_denying_the_repository() {
        let fixture = tempfile::tempdir().expect("temporary discovery path");
        let error = with_git_deadline(Duration::ZERO, || GitRepo::discover(fixture.path()))
            .err()
            .expect("an expired deadline cannot discover a repository");
        assert!(
            matches!(&error, GitError::TimedOut { args, .. } if args == "rev-parse --show-toplevel"),
            "discovery must preserve the actual timeout: {error:?}"
        );
        assert!(error.to_string().contains("was not started"), "{error}");
    }

    #[test]
    fn discovery_still_identifies_an_actual_non_repository() {
        let fixture = tempfile::tempdir().expect("temporary non-repository");
        let error = GitRepo::discover(fixture.path())
            .err()
            .expect("the fixture has no repository");
        assert!(
            matches!(&error, GitError::NotARepository { path } if path == fixture.path()),
            "{error:?}"
        );
    }

    /// Every Git command that reaches a remote runs in a process group of
    /// its own, however its arguments are spelled; local commands do not.
    #[test]
    fn remote_git_commands_are_judged_to_need_their_own_group() {
        for args in [
            &["fetch", "origin"][..],
            &[
                "-c",
                "core.hooksPath=/a path/with spaces",
                "fetch",
                "origin",
            ],
            &["push", "origin", "HEAD"],
            &["pull"],
            &["clone", "url", "dir"],
            &["ls-remote", "--symref", "origin", "HEAD"],
            &["ls-remote --refs <endpoint> refs/heads/x"],
            &[
                "-C",
                "/a path/with spaces",
                "ls-remote",
                "--heads",
                "origin",
            ],
        ] {
            assert!(git_subcommand_transfers(args), "{args:?}");
        }
        for args in [
            &["status"][..],
            &["-C", "/fetch dir", "rev-parse", "HEAD"],
            &["init --quiet --bare --template <private> <private>"],
            &[],
        ] {
            assert!(!git_subcommand_transfers(args), "{args:?}");
        }
    }

    #[test]
    fn a_git_that_outlives_its_deadline_is_killed_and_reported_as_timed_out() {
        // A stand-in for a wedged git: the runner does not care what the
        // program is, only that it has not exited when the budget runs out.
        let mut command = Command::new("sh");
        command.args(["-c", "exec sleep 30"]);
        let started = std::time::Instant::now();
        let timeout_generation_before = git_timeout_generation();
        let error = run_git_command(command, &["fetch", "origin"], Duration::from_millis(300))
            .expect_err("a sleeping git must time out");
        assert!(
            matches!(&error, GitError::TimedOut { args, .. } if args == "fetch origin"),
            "{error:?}"
        );
        assert_ne!(
            git_timeout_generation(),
            timeout_generation_before,
            "a real subprocess timeout must be observable by bounded callers"
        );
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(error.to_string().contains(GIT_TIMEOUT_ENV), "{error}");
        assert!(
            error.to_string().contains("caller caps may be shorter"),
            "{error}"
        );
        let GitError::TimedOut { detail, .. } = &error else {
            unreachable!("matched above")
        };
        assert_eq!(detail.source, GitTimeoutSource::PerCall);
        assert!(detail.started);
        assert_eq!(detail.subcommand, "fetch");
        assert_eq!(detail.limit_ms, 300);
        assert!(detail.elapsed_ms >= 250, "{detail:?}");
    }

    #[test]
    fn the_scoped_deadline_is_named_as_the_source_when_it_cuts_git_short() {
        let error = with_git_deadline(Duration::from_millis(300), || {
            let mut command = Command::new("sh");
            command.args(["-c", "exec sleep 30"]);
            run_git_command(command, &["status"], Duration::from_secs(60))
                .expect_err("the scoped deadline must stop a wedged git")
        });
        let GitError::TimedOut { detail, .. } = &error else {
            panic!("expected a timeout: {error:?}");
        };
        assert_eq!(detail.source, GitTimeoutSource::OuterDeadline);
        assert!(detail.started);
        assert!(
            error.to_string().contains("outer command deadline"),
            "{error}"
        );
        assert!(
            !error.to_string().contains("killed"),
            "the message must not claim a kill: {error}"
        );
    }

    #[test]
    fn a_spent_budget_says_git_was_not_started_and_never_says_killed() {
        let error = with_git_deadline(Duration::ZERO, || {
            let mut command = Command::new("sh");
            command.current_dir(std::env::temp_dir());
            run_git_command(
                command,
                &["-c", "core.fsmonitor=false", "status"],
                git_timeout(),
            )
            .expect_err("a spent budget cannot start git")
        });
        let GitError::TimedOut { detail, .. } = &error else {
            panic!("expected a timeout: {error:?}");
        };
        assert_eq!(detail.source, GitTimeoutSource::NotStarted);
        assert!(!detail.started);
        assert_eq!(detail.subcommand, "status");
        let message = error.to_string();
        assert!(
            message.starts_with("git status was not started"),
            "{message}"
        );
        assert!(!message.contains("killed"), "{message}");
        let json = error.timeout_json().expect("a timeout has a JSON form");
        assert_eq!(json["source"], "not_started");
        assert_eq!(json["started"], false);
        assert_eq!(json["subcommand"], "status");
    }

    #[test]
    fn the_timeout_message_reads_as_one_line_with_a_shortened_directory() {
        let per_call = GitTimeoutDetail {
            source: GitTimeoutSource::PerCall,
            started: true,
            subcommand: git_subcommand(
                "-c core.fsmonitor=false -c core.untrackedCache=false status --porcelain",
            ),
            directory: Some(git_timeout_directory(Path::new(
                "/home/someone/work/repo-a/wt-1",
            ))),
            limit_ms: 15_000,
            elapsed_ms: 16_200,
        };
        let message = per_call.message("status");
        assert!(
            message.starts_with(
                "git status timed out after 16.2 s (limit 15.0 s, per-call) in repo-a/wt-1"
            ),
            "{message}"
        );
        assert!(
            !message.contains('\n') && !message.contains("someone"),
            "{message}"
        );
        let not_started = GitTimeoutDetail {
            source: GitTimeoutSource::NotStarted,
            started: false,
            elapsed_ms: 0,
            limit_ms: 300,
            ..per_call.clone()
        };
        assert_eq!(
            not_started.message("status"),
            "git status was not started: the command's deadline had 0.3 s left in repo-a/wt-1"
        );
        assert_eq!(git_timeout_directory(Path::new("/")), ".");
    }

    #[test]
    fn an_interactive_deadline_caps_a_git_call_with_a_larger_local_budget() {
        let deadline = Instant::now() + Duration::from_millis(300);
        let _limit = limit_git_until(deadline);
        let mut command = Command::new("sh");
        command.args(["-c", "exec sleep 30"]);
        let started = Instant::now();
        let error = run_git_command(command, &["status"], Duration::from_secs(30))
            .expect_err("the enclosing inspection deadline must cap this command");
        assert!(matches!(error, GitError::TimedOut { .. }), "{error:?}");
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn an_expired_interactive_deadline_does_not_spawn_git() {
        let _limit = limit_git_until(Instant::now() - Duration::from_millis(1));
        let mut command = Command::new("sh");
        command.args(["-c", "exit 0"]);
        let error = run_git_command(command, &["status"], Duration::from_secs(30))
            .expect_err("an expired report must not start another Git command");
        assert!(matches!(error, GitError::TimedOut { .. }), "{error:?}");
    }

    /// A finish scope (#616) and a report scope (#460) share one deadline:
    /// nesting keeps the earlier instant, and either way of lifting it lifts
    /// both, so neither mechanism can cut off a write the other suspended.
    #[test]
    fn finish_and_report_deadlines_nest_and_lift_as_one() {
        let general = git_timeout();
        let report = Instant::now() + Duration::from_secs(5);
        let _report = limit_git_until(report);
        with_git_deadline(Duration::from_secs(60), || {
            assert_eq!(active_git_deadline(), Some(report), "the earlier wins");
            without_git_deadline(|| {
                assert_eq!(active_git_deadline(), None);
                assert_eq!(git_timeout(), general);
            });
            assert_eq!(active_git_deadline(), Some(report));
        });
        without_git_deadline(|| {
            assert_eq!(
                active_git_deadline(),
                None,
                "a finish lift lifts a report deadline"
            );
            assert_eq!(git_timeout(), general);
        });
        assert_eq!(active_git_deadline(), Some(report));
    }

    #[test]
    fn lifting_the_deadline_restores_the_general_budget_then_the_outer_one() {
        let general = git_timeout();
        with_git_deadline(Duration::from_secs(5), || {
            assert!(git_timeout() <= Duration::from_secs(5));
            without_git_deadline(|| assert_eq!(git_timeout(), general));
            assert!(git_timeout() <= Duration::from_secs(5));
        });
        assert_eq!(git_timeout(), general);
    }

    #[test]
    fn a_scoped_deadline_bounds_git_and_restores_the_previous_budget() {
        let previous = git_timeout();
        let started = Instant::now();
        let error = with_git_deadline(Duration::from_millis(300), || {
            let mut command = Command::new("sh");
            command.args(["-c", "exec sleep 30"]);
            run_git_command(command, &["status"], git_timeout())
                .expect_err("the scoped finish budget must stop a wedged git")
        });
        assert!(matches!(error, GitError::TimedOut { seconds: 1, .. }));
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(git_timeout(), previous);
    }

    #[test]
    fn a_git_that_finishes_in_time_returns_its_trimmed_output() {
        let mut command = Command::new("sh");
        command.args(["-c", "printf ' M path\\n'"]);
        let out = run_git_command(command, &["status"], Duration::from_secs(30)).unwrap();
        assert_eq!(out, " M path");
    }

    #[test]
    fn the_timeout_defaults_to_ten_minutes_and_honours_a_positive_override() {
        assert_eq!(git_timeout_from(None), Duration::from_secs(600));
        assert_eq!(git_timeout_from(Some("")), Duration::from_secs(600));
        assert_eq!(git_timeout_from(Some("0")), Duration::from_secs(600));
        assert_eq!(git_timeout_from(Some("soon")), Duration::from_secs(600));
        assert_eq!(git_timeout_from(Some(" 45 ")), Duration::from_secs(45));
    }
}

#[cfg(test)]
mod local_branch_tips_tests {
    use super::*;

    fn run(root: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(root)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.test")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.test")
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// The listing stands in for one `resolve_ref` per session on the cleanup
    /// plan behind `broker status`, so it must give the same answer: every
    /// local branch at the commit `resolve_ref` reports, and nothing for a
    /// branch that does not exist.
    #[test]
    fn lists_every_local_branch_at_the_commit_resolve_ref_reports() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        run(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("a.txt"), "one\n").expect("write");
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "first"]);
        run(root, &["branch", "agent/kept"]);
        std::fs::write(root.join("a.txt"), "two\n").expect("write");
        run(root, &["commit", "-qam", "second"]);
        run(root, &["branch", "agent/moved"]);

        let repo = GitRepo::discover(root).expect("discover");
        let tips = repo.local_branch_tips().expect("listing");
        for name in [
            "refs/heads/main",
            "refs/heads/agent/kept",
            "refs/heads/agent/moved",
        ] {
            assert_eq!(tips.get(name), repo.resolve_ref(name).as_ref(), "{name}");
        }
        assert_ne!(
            tips["refs/heads/agent/kept"],
            tips["refs/heads/agent/moved"]
        );
        assert_eq!(tips.len(), 3, "{tips:?}");
        assert!(!tips.contains_key("refs/heads/agent/gone"));
    }
}

/// The batched commit questions submit asks (#463) must answer exactly what
/// the per-commit ones did, on every kind of commit a session carries.
#[cfg(test)]
mod batched_commit_tests {
    use super::*;

    fn fixture_git_command() -> Command {
        let mut command = Command::new("git");
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
        command
    }

    fn run(root: &Path, args: &[&str]) -> String {
        let out = fixture_git_command()
            .args(args)
            .current_dir(root)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.test")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.test")
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn patch_ids_for_log_args(
        root: &Path,
        commits: &[String],
        log_args: &[&str],
    ) -> (BTreeMap<String, String>, Vec<u8>) {
        use std::io::Write as _;

        let mut log = fixture_git_command()
            .args(log_args)
            .current_dir(root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn fixture git log");
        {
            let mut stdin = log.stdin.take().expect("git log stdin");
            for commit in commits {
                writeln!(stdin, "{commit}").expect("write commit to git log");
            }
        }
        let log_output = log.wait_with_output().expect("wait for git log");
        assert!(
            log_output.status.success(),
            "git {log_args:?}: {}",
            String::from_utf8_lossy(&log_output.stderr)
        );
        assert!(
            log_output.stdout.len() <= 64 * 1024,
            "fixture patch stream exceeded its small bound: {} bytes",
            log_output.stdout.len()
        );

        let mut patch_id = fixture_git_command()
            .args(PATCH_ID_ARGS)
            .current_dir(root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn fixture git patch-id");
        patch_id
            .stdin
            .take()
            .expect("git patch-id stdin")
            .write_all(&log_output.stdout)
            .expect("write patch stream to git patch-id");
        let patch_output = patch_id.wait_with_output().expect("wait for git patch-id");
        assert!(
            patch_output.status.success(),
            "git patch-id --verbatim: {}",
            String::from_utf8_lossy(&patch_output.stderr)
        );

        let mut patch_ids = BTreeMap::new();
        for line in String::from_utf8_lossy(&patch_output.stdout).lines() {
            let mut fields = line.split_whitespace();
            if let (Some(patch), Some(commit)) = (fields.next(), fields.next()) {
                patch_ids.insert(commit.to_string(), patch.to_string());
            }
        }
        (patch_ids, log_output.stdout)
    }

    #[test]
    fn only_commits_sharing_a_changed_path_set_have_their_patches_compared() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        let commit = |path: &str, body: &str| {
            std::fs::write(root.join(path), body).unwrap();
            run(root, &["add", "--", path]);
            run(root, &["commit", "-qm", path]);
            run(root, &["rev-parse", "HEAD"])
        };
        run(root, &["init", "-q", "-b", "main"]);
        commit("base", "base\n");
        run(root, &["branch", "session"]);
        // A name Git quotes in a listing, so quoting is exercised on both sides.
        let shared = "caf\u{e9} notes.txt";
        let unrelated = [commit("a", "a\n"), commit("b", "b\n")];
        run(root, &["checkout", "-q", "session"]);
        let session = commit(shared, "session\n");
        run(root, &["checkout", "-q", "main"]);
        run(root, &["cherry-pick", "session"]);
        let carrier = run(root, &["rev-parse", "HEAD"]);
        let same_path_other_patch = commit(shared, "session\nand more\n");

        let repo = GitRepo::discover(root).unwrap();
        let left = repo
            .cherry_side_commits("main...session", "--left-only")
            .unwrap();
        let right = repo
            .cherry_side_commits("main...session", "--right-only")
            .unwrap();
        let mut cache = PatchIdCache::default();
        let comparable = repo
            .commits_sharing_changed_paths(&left, &right, &mut cache)
            .unwrap();
        assert_eq!(
            comparable.iter().collect::<std::collections::BTreeSet<_>>(),
            [&carrier, &same_path_other_patch, &session]
                .into_iter()
                .collect(),
            "commits changing other paths cannot be patch-equivalent"
        );
        assert!(unrelated.iter().all(|commit| !comparable.contains(commit)));

        // Narrowing changes which patches are rendered, never the marks.
        let all = left
            .iter()
            .chain(&right)
            .map(|(commit, _)| commit.clone())
            .collect::<Vec<_>>();
        let patch_ids = repo.first_parent_patch_ids(&all).unwrap();
        let marks = |listed: &[(String, bool)], other: &[(String, bool)]| {
            listed
                .iter()
                .map(|(commit, _)| {
                    let equivalent = other
                        .iter()
                        .any(|(candidate, _)| patch_ids[candidate] == patch_ids[commit]);
                    (commit.clone(), equivalent)
                })
                .collect::<Vec<_>>()
        };
        let paired = repo
            .cherry_marked_both_cached("main", "session", &mut cache)
            .unwrap();
        assert_eq!(paired.left_only, marks(&left, &right));
        assert_eq!(paired.right_only, marks(&right, &left));
        assert_eq!(paired.right_only, vec![(session, true)]);
        assert_eq!(
            repo.cherry_marked("main", "session", CherrySide::Left)
                .unwrap(),
            paired.left_only
        );
        assert_eq!(
            cache.entries.len(),
            3,
            "only the comparable commits were hashed"
        );
    }

    #[test]
    fn patch_id_cache_reuses_complete_batches_without_changing_cherry_marks() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        run(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("base"), "base\n").unwrap();
        run(root, &["add", "base"]);
        run(root, &["commit", "-qm", "base"]);
        run(root, &["branch", "worker1"]);
        run(root, &["branch", "worker2"]);
        std::fs::write(root.join("target"), "target\n").unwrap();
        run(root, &["add", "target"]);
        run(root, &["commit", "-qm", "target"]);
        run(root, &["commit", "--allow-empty", "-qm", "empty"]);
        let empty = run(root, &["rev-parse", "HEAD"]);
        for branch in ["worker1", "worker2"] {
            run(root, &["checkout", "-q", branch]);
            std::fs::write(root.join(branch), format!("{branch}\n")).unwrap();
            run(root, &["add", branch]);
            run(root, &["commit", "-qm", branch]);
            // An empty commit on each side shares the target's empty path
            // set, so the target's empty commit is hashed and cached.
            run(root, &["commit", "--allow-empty", "-qm", "empty"]);
        }
        let repo = GitRepo::discover(root).unwrap();
        let mut cache = PatchIdCache::default();
        for branch in ["worker1", "worker2"] {
            let expected = repo.cherry_marked_both("main", branch).unwrap();
            let actual = repo
                .cherry_marked_both_cached("main", branch, &mut cache)
                .unwrap();
            assert_eq!(actual, expected);
        }
        assert!(
            cache.hits >= 2,
            "the second comparison must reuse target patches"
        );
        assert_eq!(cache.entries.get(&(repo.root.clone(), empty)), Some(&None));

        let before = cache.entries.clone();
        let bad = "0000000000000000000000000000000000000001".to_string();
        assert!(
            repo.cached_first_parent_patch_ids(&[bad], &mut cache)
                .is_err()
        );
        assert_eq!(
            cache.entries, before,
            "a failed batch must not populate the cache"
        );

        let deadline = limit_git_until(Instant::now() - Duration::from_millis(1));
        let existing = before.keys().next().unwrap().1.clone();
        assert!(matches!(
            repo.cached_first_parent_patch_ids(&[existing], &mut cache),
            Err(GitError::TimedOut { .. })
        ));
        drop(deadline);
        assert_eq!(
            cache.entries, before,
            "an expired query must not change cached evidence"
        );
    }

    #[test]
    fn empty_opposite_cherry_comparison_skips_patch_streams() {
        const ROOT: &str = "AETHYME_EMPTY_OPPOSITE_TEST_ROOT";
        const MODE: &str = "AETHYME_EMPTY_OPPOSITE_TEST_MODE";
        const TEST: &str =
            "git::batched_commit_tests::empty_opposite_cherry_comparison_skips_patch_streams";
        if let Some(root) = std::env::var_os(ROOT) {
            let root = PathBuf::from(root);
            let repo = GitRepo { root: root.clone() };
            let edit = run(&root, &["rev-parse", "main~1"]);
            let empty = run(&root, &["rev-parse", "main"]);
            if std::env::var(MODE).unwrap() == "ancestry" {
                let expected = vec![(empty, false), (edit, false)];
                assert_eq!(
                    repo.cherry_marked("base", "main", CherrySide::Right)
                        .unwrap(),
                    expected
                );
                assert_eq!(
                    repo.cherry_marked("main", "base", CherrySide::Left)
                        .unwrap(),
                    expected
                );
                assert!(
                    repo.cherry_marked("base", "main", CherrySide::Left)
                        .unwrap()
                        .is_empty()
                );
                let paired = repo.cherry_marked_both("base", "main").unwrap();
                assert!(paired.left_only.is_empty());
                assert_eq!(paired.right_only, expected);
            } else {
                let copied = run(&root, &["rev-parse", "copied"]);
                assert_eq!(
                    repo.cherry_marked("main", "copied", CherrySide::Right)
                        .unwrap(),
                    vec![(copied, true)]
                );
            }
            return;
        }

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        run(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("payload.bin"), [0_u8, 1, 2]).unwrap();
        run(root, &["add", "payload.bin"]);
        run(root, &["commit", "-qm", "base"]);
        run(root, &["branch", "base"]);
        std::fs::write(root.join("payload.bin"), [0_u8, 2, 3]).unwrap();
        run(root, &["commit", "-qam", "binary edit"]);
        run(root, &["commit", "--allow-empty", "-qm", "empty"]);
        run(root, &["switch", "-q", "-c", "copied", "base"]);
        run(root, &["cherry-pick", "-x", "main~1"]);

        for mode in ["ancestry", "divergent"] {
            let trace = root.join(format!("{mode}-trace.json"));
            let mut child = Command::new(std::env::current_exe().unwrap());
            child.args(["--exact", TEST, "--nocapture"]);
            for (key, _) in std::env::vars_os() {
                if key.to_string_lossy().starts_with("GIT_") {
                    child.env_remove(key);
                }
            }
            let output = child
                .env(ROOT, root)
                .env(MODE, mode)
                .env("GIT_TRACE2_EVENT", &trace)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            let events = std::fs::read_to_string(trace).unwrap();
            let mut saw_rev_list = false;
            let mut saw_patch_stream = false;
            for line in events.lines() {
                let event: serde_json::Value = serde_json::from_str(line).unwrap();
                if event["event"] != "start" {
                    continue;
                }
                let Some(argv) = event["argv"].as_array() else {
                    continue;
                };
                saw_rev_list |= argv.iter().any(|arg| arg == "rev-list");
                saw_patch_stream |= argv.iter().any(|arg| arg == "patch-id" || arg == "log");
            }
            assert!(saw_rev_list, "positive trace witness missing for {mode}");
            assert_eq!(
                saw_patch_stream,
                mode == "divergent",
                "patch stream for {mode}"
            );
        }
    }

    #[test]
    fn paired_cherry_comparison_streams_patch_ids_once() {
        const ROOT: &str = "AETHYME_PAIRED_CHERRY_TEST_ROOT";
        const TEST: &str =
            "git::batched_commit_tests::paired_cherry_comparison_streams_patch_ids_once";
        if let Some(root) = std::env::var_os(ROOT) {
            let repo = GitRepo {
                root: PathBuf::from(root),
            };
            let paired = repo.cherry_marked_both("left", "main").unwrap();
            assert_eq!(paired.left_only.len(), 1);
            assert!(
                paired.left_only[0].1,
                "the cherry-picked patch is present on the right"
            );
            assert_eq!(
                paired
                    .right_only
                    .iter()
                    .map(|(_, equivalent)| *equivalent)
                    .collect::<Vec<_>>(),
                vec![false, false, true],
                "the empty and distinct patches do not match; the cherry-pick does"
            );
            return;
        }

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        run(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("a.txt"), "base\n").unwrap();
        run(root, &["add", "a.txt"]);
        run(root, &["commit", "-qm", "base"]);
        run(root, &["branch", "base"]);
        run(root, &["switch", "-q", "-c", "left", "base"]);
        std::fs::write(root.join("a.txt"), "shared patch\n").unwrap();
        run(root, &["commit", "-qam", "left patch"]);
        run(root, &["switch", "-q", "main"]);
        run(root, &["cherry-pick", "-x", "left"]);
        std::fs::write(root.join("b.txt"), "right-only change\n").unwrap();
        run(root, &["add", "b.txt"]);
        run(root, &["commit", "-qm", "right-only patch"]);
        run(root, &["commit", "--allow-empty", "-qm", "empty patch"]);

        let trace = root.join("paired-trace.json");
        let mut child = Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", TEST, "--nocapture"]);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                child.env_remove(key);
            }
        }
        let output = child
            .env(ROOT, root)
            .env("GIT_TRACE2_EVENT", &trace)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );

        let events = std::fs::read_to_string(trace).unwrap();
        let (mut rev_lists, mut logs, mut patch_ids) = (0, 0, 0);
        for line in events.lines() {
            let event: serde_json::Value = serde_json::from_str(line).unwrap();
            if event["event"] != "start" {
                continue;
            }
            let Some(argv) = event["argv"].as_array() else {
                continue;
            };
            if argv.iter().any(|arg| arg == "rev-list") {
                rev_lists += 1;
            }
            if argv.iter().any(|arg| arg == "log") {
                logs += 1;
            }
            if argv.iter().any(|arg| arg == "patch-id") {
                patch_ids += 1;
            }
        }
        assert_eq!(rev_lists, 2, "one commit listing for each side");
        assert_eq!(
            logs, 2,
            "one path listing, then one git log stream for the comparable patches"
        );
        assert_eq!(
            patch_ids, 1,
            "all candidate patches share one patch-id stream"
        );
    }

    #[test]
    fn paired_cherry_comparison_matches_one_sided_for_unrelated_roots() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        run(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("left.txt"), "left root\n").unwrap();
        run(root, &["add", "left.txt"]);
        run(root, &["commit", "-qm", "left root"]);
        run(root, &["checkout", "--orphan", "unrelated"]);
        std::fs::write(root.join("right.txt"), "right root\n").unwrap();
        run(root, &["add", "right.txt"]);
        run(root, &["commit", "-qm", "unrelated root"]);

        let repo = GitRepo {
            root: root.to_path_buf(),
        };
        let paired = repo.cherry_marked_both("main", "unrelated").unwrap();
        assert_eq!(paired.left_only.len(), 1);
        assert!(
            !paired.left_only[0].1,
            "a parentless commit has no patch id"
        );
        assert_eq!(paired.right_only.len(), 1);
        assert!(
            !paired.right_only[0].1,
            "a parentless commit has no patch id"
        );
        assert_eq!(
            paired.left_only,
            repo.cherry_marked("main", "unrelated", CherrySide::Left)
                .unwrap()
        );
        assert_eq!(
            paired.right_only,
            repo.cherry_marked("main", "unrelated", CherrySide::Right)
                .unwrap()
        );
    }

    #[test]
    fn batched_changed_paths_and_listings_match_the_per_item_answers() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        run(root, &["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(root.join("dir")).unwrap();
        for path in ["a.txt", "dir/b.txt", "[x].txt", "caf\u{e9}.txt"] {
            std::fs::write(root.join(path), "one\n").unwrap();
        }
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "root"]);
        run(root, &["mv", "a.txt", "dir/a.txt"]);
        run(root, &["commit", "-qm", "rename"]);
        run(root, &["commit", "-q", "--allow-empty", "-m", "empty"]);
        run(root, &["checkout", "-q", "-b", "side", "HEAD~1"]);
        std::fs::write(root.join("side.txt"), "side\n").unwrap();
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "side"]);
        run(root, &["checkout", "-q", "main"]);
        run(root, &["merge", "-q", "--no-ff", "-m", "merge", "side"]);

        let repo = GitRepo::discover(root).unwrap();
        let commits = run(root, &["rev-list", "--reverse", "HEAD"])
            .lines()
            .map(str::to_string)
            .collect::<Vec<_>>();
        assert_eq!(commits.len(), 5);
        assert_eq!(
            repo.commits_changed_paths(&commits).unwrap(),
            commits
                .iter()
                .flat_map(|commit| repo.commit_changed_paths(commit).unwrap())
                .collect::<Vec<_>>()
        );
        assert!(repo.commits_changed_paths(&[]).unwrap().is_empty());

        let mut paths = [
            "a.txt",
            "dir/b.txt",
            "[x].txt",
            "x.txt",
            "dir",
            "caf\u{e9}.txt",
        ]
        .map(str::to_string)
        .to_vec();
        paths.extend((0..300).map(|index| format!("absent-{index}")));
        paths.push("side.txt".into());
        let listed = repo.paths_listed_at("HEAD", &paths).unwrap();
        for path in &listed {
            assert!(repo.blob_at("HEAD", path).is_some(), "{path}");
        }
        for path in ["dir/b.txt", "[x].txt", "caf\u{e9}.txt", "side.txt"] {
            assert!(listed.contains(path), "{path}");
        }
        assert!(!listed.contains("a.txt") && !listed.contains("x.txt"));
    }

    #[test]
    fn batched_shapes_and_patch_ids_match_the_per_commit_answers() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        run(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("a.txt"), "one\ntwo\nthree\n").expect("write");
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "root"]);
        let root_commit = run(root, &["rev-parse", "HEAD"]);
        // An ordinary edit.
        std::fs::write(root.join("a.txt"), "one\n2\nthree\n").expect("write");
        run(root, &["commit", "-qam", "edit"]);
        // A rename with an edit.
        run(root, &["mv", "a.txt", "b.txt"]);
        std::fs::write(root.join("b.txt"), "one\n2\nthree\nfour\n").expect("write");
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "rename"]);
        // Pair binary add, modify, and delete patches with text hunks so the
        // patch-id has an independent textual contribution as well as the
        // binary pre/post object IDs.
        std::fs::write(root.join("b.txt"), "one\n2\nthree\nfour\nadd\n").expect("write");
        std::fs::write(root.join("blob.bin"), [0_u8, 159, 146, 150, 0, 7]).expect("write");
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "mixed binary add"]);
        let mixed_binary_add = run(root, &["rev-parse", "HEAD"]);

        std::fs::write(root.join("b.txt"), "one\n2\nthree\nfour\nmodify\n").expect("write");
        std::fs::write(root.join("blob.bin"), [0_u8, 158, 147, 149, 0, 8]).expect("write");
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "mixed binary modify"]);
        let mixed_binary_modify = run(root, &["rev-parse", "HEAD"]);

        std::fs::write(root.join("b.txt"), "one\n2\nthree\nfour\ndelete\n").expect("write");
        std::fs::remove_file(root.join("blob.bin")).expect("remove binary file");
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "mixed binary delete"]);
        let mixed_binary_delete = run(root, &["rev-parse", "HEAD"]);

        // Keep a binary-only change too, but compare its result to Git's
        // legacy producer instead of assuming patch-id emits or omits it.
        std::fs::write(root.join("pure.bin"), [0_u8, 1, 0, 2, 255]).expect("write");
        run(root, &["add", "pure.bin"]);
        run(root, &["commit", "-qm", "pure binary"]);
        let pure_binary = run(root, &["rev-parse", "HEAD"]);

        // A mode change.
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(root.join("b.txt"), std::fs::Permissions::from_mode(0o755))
                .expect("chmod");
        }
        run(root, &["commit", "-qam", "mode"]);
        // An empty commit has no patch id.
        run(root, &["commit", "-q", "--allow-empty", "-m", "empty"]);
        let empty_commit = run(root, &["rev-parse", "HEAD"]);
        // A merge, whose patch id is its diff against the first parent.
        run(root, &["switch", "-q", "-c", "side", "HEAD~2"]);
        std::fs::write(root.join("side.txt"), "side\n").expect("write");
        run(root, &["add", "side.txt"]);
        run(root, &["commit", "-qm", "side"]);
        run(root, &["switch", "-q", "main"]);
        run(
            root,
            &["merge", "-q", "--no-ff", "-m", "merge side", "side"],
        );
        let merge = run(root, &["rev-parse", "HEAD"]);
        // A cherry-pick of the side commit is patch-identical to it.
        run(root, &["switch", "-q", "-c", "picked", "HEAD~1"]);
        run(root, &["cherry-pick", "side"]);
        run(root, &["switch", "-q", "main"]);

        let repo = GitRepo::discover(root).expect("repo");
        let mut commits = run(root, &["rev-list", "--reverse", "--all"])
            .lines()
            .map(str::to_string)
            .collect::<Vec<_>>();
        commits.dedup();
        let shapes = repo.commit_shapes(&commits).expect("shapes");
        let with_parents = commits
            .iter()
            .filter(|commit| !shapes[*commit].parents.is_empty())
            .cloned()
            .collect::<Vec<_>>();
        let patch_ids = repo
            .first_parent_patch_ids(&with_parents)
            .expect("patch ids");

        // Keep the independent binary-patch oracle under the same pinned diff
        // semantics; its only producer difference is `--binary` vs
        // `--full-index`.
        let mut legacy_binary_log_args = vec!["log", "--no-walk=unsorted", "--stdin", "-p"];
        legacy_binary_log_args.extend(patch_id_diff_args());
        legacy_binary_log_args.extend([
            "--binary",
            "--diff-merges=first-parent",
            "--format=commit %H",
        ]);
        let (legacy_patch_ids, legacy_log) =
            patch_ids_for_log_args(root, &with_parents, &legacy_binary_log_args);
        let production_log_args = first_parent_patch_id_log_args();
        let (full_index_patch_ids, full_index_log) =
            patch_ids_for_log_args(root, &with_parents, &production_log_args);
        assert_eq!(
            patch_ids, legacy_patch_ids,
            "optimized stream vs old --binary producer"
        );
        assert_eq!(
            patch_ids, full_index_patch_ids,
            "production args vs full-index stream"
        );
        let legacy_log = String::from_utf8_lossy(&legacy_log);
        let full_index_log = String::from_utf8_lossy(&full_index_log);
        assert!(
            legacy_log.contains("GIT binary patch"),
            "legacy binary control"
        );
        assert!(
            full_index_log.contains("Binary files"),
            "binary diff marker"
        );
        assert!(
            !full_index_log.contains("GIT binary patch"),
            "full-index output must not include encoded binary bodies"
        );
        for commit in [
            &mixed_binary_add,
            &mixed_binary_modify,
            &mixed_binary_delete,
        ] {
            assert!(
                patch_ids.contains_key(commit),
                "mixed text/binary patch {commit}"
            );
            assert_eq!(
                patch_ids.get(commit),
                legacy_patch_ids.get(commit),
                "mixed text/binary patch {commit}"
            );
        }
        assert_eq!(
            patch_ids.get(&pure_binary),
            legacy_patch_ids.get(&pure_binary),
            "pure binary patch parity must follow Git's result without assuming an ID"
        );
        let side = run(root, &["rev-parse", "side"]);
        assert_eq!(
            patch_ids.get(&merge),
            patch_ids.get(&side),
            "merge patch ID uses the first-parent diff"
        );

        for commit in &commits {
            let parents = repo.commit_parents(commit).expect("parents");
            assert_eq!(shapes[commit].parents, parents, "{commit}");
            assert_eq!(
                shapes[commit].tree,
                repo.commit_tree_id(commit).expect("tree"),
                "{commit}"
            );
            let expected = match parents.first() {
                Some(parent) => repo.patch_id_between(parent, commit).expect("patch id"),
                None => None,
            };
            assert_eq!(patch_ids.get(commit).cloned(), expected, "{commit}");
        }
        assert!(
            !patch_ids.contains_key(&root_commit),
            "root commit has no patch ID"
        );
        assert!(
            !patch_ids.contains_key(&empty_commit),
            "empty commit has no patch ID"
        );
        let picked = run(root, &["rev-parse", "picked"]);
        assert_ne!(side, picked);
        assert_eq!(
            patch_ids[&side], patch_ids[&picked],
            "a cherry-pick keeps its patch id"
        );

        let missing = vec!["0000000000000000000000000000000000000001".to_string()];
        assert!(repo.commit_shapes(&missing).is_err());
    }

    #[test]
    fn oversized_commit_batch_is_rejected_before_staging() {
        let commits = vec!["x".repeat(MAX_GIT_BATCH_INPUT_BYTES + 1)];
        let deadline = Instant::now() + Duration::from_secs(5);
        assert!(matches!(
            git_batch_input(&commits, deadline),
            Err(GitBatchInputError::TooLarge)
        ));
    }

    #[test]
    fn expired_commit_batch_staging_refuses_before_writing_input() {
        let commits = vec!["0123456789abcdef".to_string()];
        let deadline = Instant::now() - Duration::from_millis(1);
        assert!(matches!(
            git_batch_input(&commits, deadline),
            Err(GitBatchInputError::TimedOut)
        ));
    }

    #[test]
    fn streamed_batch_git_helpers_refuse_an_expired_inspection_before_spawning() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        run(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("tracked.txt"), "fixture\n").expect("write");
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "fixture"]);
        let repo = GitRepo::discover(root).expect("repo");
        let head = repo.head_commit().expect("head");
        let deadline = limit_git_until(Instant::now() - Duration::from_millis(1));
        let before = git_timeout_generation();

        let shapes = repo.commit_shapes(std::slice::from_ref(&head));
        assert!(
            matches!(shapes, Err(GitError::TimedOut { ref args, .. }) if args.starts_with("log --no-walk=unsorted --stdin")),
            "commit shape batch must respect the active report deadline: {shapes:?}"
        );
        let patch_ids = repo.first_parent_patch_ids(&[head]);
        assert!(
            matches!(patch_ids, Err(GitError::TimedOut { ref args, .. }) if args.contains("patch-id --verbatim")),
            "streamed patch-id batch must respect the active report deadline: {patch_ids:?}"
        );
        assert_eq!(git_timeout_generation(), before + 2);
        drop(deadline);
    }

    /// A port that differs only in whitespace is different work: re-indented
    /// Python or tabs turned into spaces change what the code does. Every
    /// patch comparison -- batched, per-commit and `cherry_marked` -- must
    /// tell it apart from the original, while an exact cherry-pick still
    /// matches.
    #[test]
    fn a_whitespace_only_difference_is_never_the_same_patch() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        run(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("job.py"), "def job():\n    return 1\n").expect("write");
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "root"]);
        let base = run(root, &["rev-parse", "HEAD"]);
        // Upstream: the change, indented with spaces.
        std::fs::write(
            root.join("job.py"),
            "def job():\n    if ready():\n        return 1\n",
        )
        .expect("write");
        run(root, &["commit", "-qam", "guard"]);
        // A session that made the same change with a tab: not the same work.
        run(root, &["switch", "-q", "-c", "tabbed", &base]);
        std::fs::write(
            root.join("job.py"),
            "def job():\n    if ready():\n\treturn 1\n",
        )
        .expect("write");
        run(root, &["commit", "-qam", "guard"]);
        // A session that cherry-picked the exact change: the same work.
        run(root, &["switch", "-q", "-c", "exact", &base]);
        // `-x` changes the message, so the pick is a distinct commit.
        run(root, &["cherry-pick", "-x", "main"]);

        let repo = GitRepo::discover(root).expect("repo");
        let upstream = run(root, &["rev-parse", "main"]);
        let tabbed = run(root, &["rev-parse", "tabbed"]);
        let exact = run(root, &["rev-parse", "exact"]);

        let batched = repo
            .first_parent_patch_ids(&[upstream.clone(), tabbed.clone(), exact.clone()])
            .expect("patch ids");
        assert_ne!(batched[&upstream], batched[&tabbed], "batched");
        assert_eq!(batched[&upstream], batched[&exact], "batched");
        let single = |commit: &str| {
            repo.patch_id_between(&base, commit)
                .expect("patch id")
                .expect("non-empty")
        };
        assert_ne!(single(&upstream), single(&tabbed), "per-commit");
        assert_eq!(single(&upstream), single(&exact), "per-commit");

        let marked = |branch: &str| {
            repo.cherry_marked("main", branch, CherrySide::Right)
                .expect("cherry marked")
        };
        assert_eq!(marked("tabbed"), vec![(tabbed, false)], "not landed");
        assert_eq!(marked("exact"), vec![(exact, true)], "landed");

        let tabbed_paired = repo
            .cherry_marked_both("main", "tabbed")
            .expect("paired whitespace comparison");
        assert_eq!(
            tabbed_paired.left_only,
            repo.cherry_marked("main", "tabbed", CherrySide::Left)
                .expect("left-side whitespace comparison")
        );
        assert_eq!(tabbed_paired.right_only, marked("tabbed"));
        let exact_paired = repo
            .cherry_marked_both("main", "exact")
            .expect("paired exact comparison");
        assert_eq!(
            exact_paired.left_only,
            repo.cherry_marked("main", "exact", CherrySide::Left)
                .expect("left-side exact comparison")
        );
        assert_eq!(exact_paired.right_only, marked("exact"));
    }

    #[cfg(unix)]
    #[test]
    fn patch_id_producers_ignore_textconv_and_external_diff_configuration() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        run(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join(".gitattributes"), "*.txt diff=normalize\n")
            .expect("write attributes");
        std::fs::write(root.join("sample.txt"), "base raw\n").expect("write base");
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "base"]);
        let base = run(root, &["rev-parse", "HEAD"]);

        run(root, &["switch", "-q", "-c", "session"]);
        std::fs::write(root.join("sample.txt"), "session raw\n").expect("write session");
        run(root, &["commit", "-qam", "session"]);
        let session = run(root, &["rev-parse", "HEAD"]);

        run(root, &["switch", "-q", "-c", "candidate-match", &base]);
        std::fs::write(root.join("sample.txt"), "session raw\n").expect("write match");
        run(root, &["commit", "-qam", "matching candidate"]);
        let matching = run(root, &["rev-parse", "HEAD"]);

        run(root, &["switch", "-q", "-c", "candidate-different", &base]);
        std::fs::write(root.join("sample.txt"), "candidate raw\n").expect("write mismatch");
        run(root, &["commit", "-qam", "different candidate"]);
        let different = run(root, &["rev-parse", "HEAD"]);

        let textconv = root.join("normalize.sh");
        std::fs::write(
            &textconv,
            "#!/bin/sh\nif grep -q 'base raw' \"$1\"; then printf 'old normalized\\n'; else printf 'new normalized\\n'; fi\n",
        )
        .expect("write textconv");
        std::fs::set_permissions(&textconv, std::fs::Permissions::from_mode(0o755))
            .expect("chmod textconv");
        let external_diff = root.join("external-diff.sh");
        std::fs::write(
            &external_diff,
            "#!/bin/sh\nprintf '%s\\n' 'diff --git a/sample.txt b/sample.txt' '--- a/sample.txt' '+++ b/sample.txt' '@@ -1 +1 @@' '-old normalized' '+new normalized'\n",
        )
        .expect("write external diff");
        std::fs::set_permissions(&external_diff, std::fs::Permissions::from_mode(0o755))
            .expect("chmod external diff");
        run(
            root,
            &[
                "config",
                "diff.normalize.textconv",
                textconv.to_str().expect("utf-8 path"),
            ],
        );
        run(
            root,
            &[
                "config",
                "diff.external",
                external_diff.to_str().expect("utf-8 path"),
            ],
        );
        run(root, &["config", "diff.noprefix", "true"]);
        run(root, &["config", "color.ui", "always"]);

        let repo = GitRepo::discover(root).expect("repo");
        let session_patch = repo
            .patch_id_between(&base, &session)
            .expect("session patch")
            .expect("non-empty patch");
        let candidate_patches = repo
            .first_parent_patch_ids(&[matching.clone(), different.clone()])
            .expect("candidate patches");

        assert_eq!(candidate_patches.get(&matching), Some(&session_patch));
        assert_ne!(candidate_patches.get(&different), Some(&session_patch));
    }

    #[test]
    fn patch_ids_and_path_census_include_gitlink_changes_despite_ignore_config() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        run(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("note.txt"), "base note\n").expect("write base");
        run(root, &["add", "note.txt"]);
        run(
            root,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                "160000,1111111111111111111111111111111111111111,submodule",
            ],
        );
        run(root, &["commit", "-qm", "base"]);
        let base = run(root, &["rev-parse", "HEAD"]);

        run(root, &["switch", "-q", "-c", "session"]);
        std::fs::write(root.join("note.txt"), "shared note change\n").expect("write session");
        run(root, &["add", "note.txt"]);
        run(
            root,
            &[
                "update-index",
                "--cacheinfo",
                "160000,2222222222222222222222222222222222222222,submodule",
            ],
        );
        run(root, &["commit", "-qm", "session changes gitlink"]);
        let session = run(root, &["rev-parse", "HEAD"]);

        run(root, &["switch", "-q", "-c", "candidate", &base]);
        std::fs::write(root.join("note.txt"), "shared note change\n").expect("write candidate");
        run(root, &["commit", "-qam", "candidate changes text only"]);
        let candidate = run(root, &["rev-parse", "HEAD"]);
        run(root, &["config", "diff.ignoreSubmodules", "all"]);

        let repo = GitRepo::discover(root).expect("repo");
        let changed = repo
            .changed_between(&base, &session)
            .expect("changed paths");
        assert!(
            changed.iter().any(|path| path == "submodule"),
            "{changed:?}"
        );

        let session_patch = repo
            .patch_id_between(&base, &session)
            .expect("session patch")
            .expect("non-empty patch");
        let candidate_patch = repo
            .first_parent_patch_ids(std::slice::from_ref(&candidate))
            .expect("candidate patches");
        assert_ne!(candidate_patch.get(&candidate), Some(&session_patch));
        assert!(
            !repo
                .paths_equal(&session, &candidate, &changed)
                .expect("compare gitlink paths")
        );
    }

    #[cfg(unix)]
    #[test]
    fn paths_equal_is_literal_and_bounded_across_mode_only_changes() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        run(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("mode.sh"), "#!/bin/sh\nexit 0\n").expect("write mode file");
        std::fs::write(root.join(":(exclude)literal.txt"), "before\n").expect("write literal path");
        std::fs::write(root.join("stable.txt"), "stable\n").expect("write stable");
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "base"]);
        let base = run(root, &["rev-parse", "HEAD"]);

        run(root, &["switch", "-q", "-c", "session"]);
        std::fs::set_permissions(root.join("mode.sh"), std::fs::Permissions::from_mode(0o755))
            .expect("chmod mode file");
        std::fs::write(root.join(":(exclude)literal.txt"), "after\n").expect("modify literal path");
        run(root, &["commit", "-qam", "mode and literal path change"]);
        let head = run(root, &["rev-parse", "HEAD"]);

        let repo = GitRepo::discover(root).expect("repo");
        let mut paths = vec!["stable.txt".to_string(); MAX_LITERAL_PATHSPEC_BATCH_COUNT + 1];
        paths.push("mode.sh".to_string());
        assert!(
            !repo
                .paths_equal(&base, &head, &paths)
                .expect("mode compare")
        );
        assert!(
            !repo
                .paths_equal(&base, &head, &[":(exclude)literal.txt".to_string()])
                .expect("literal path compare")
        );
    }

    #[test]
    fn small_overlap_scan_matches_full_untracked_intersection() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        run(root, &["init", "-q", "-b", "main"]);
        std::fs::create_dir(root.join("dir")).unwrap();
        std::fs::write(root.join(".gitignore"), "ignored\n").unwrap();
        for path in [
            "-dash",
            ":(exclude)x",
            "[a]*",
            "ignored",
            "dir/file",
            "other",
        ] {
            std::fs::write(root.join(path), "text").unwrap();
        }
        let repo = GitRepo::discover(root).unwrap();
        let mut paths = ["-dash", ":(exclude)x", "[a]*", "ignored", "dir", "missing"]
            .map(String::from)
            .to_vec();
        let full = repo.untracked_paths_readonly().unwrap();
        for count in [6, 32, 33] {
            paths.resize(count, "dir/file".into());
            let actual = repo.untracked_candidates_readonly(&paths).unwrap();
            assert!(
                actual
                    .iter()
                    .filter(|p| paths.contains(p))
                    .eq(full.iter().filter(|p| paths.contains(p)))
            );
        }
    }

    #[test]
    fn changed_between_preserves_rename_projection_and_full_census_reports_both_paths() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        run(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("before.txt"), "same content\n").expect("write before");
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "base"]);
        let base = run(root, &["rev-parse", "HEAD"]);

        std::fs::rename(root.join("before.txt"), root.join("after.txt")).expect("rename");
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "rename"]);
        run(root, &["config", "diff.renames", "true"]);

        let head = run(root, &["rev-parse", "HEAD"]);
        let repo = GitRepo::discover(root).expect("repo");
        let changed = repo.changed_between(&base, &head).expect("changed paths");
        assert_eq!(changed, vec!["after.txt"]);

        let complete = repo
            .changed_between_all_paths(&base, &head)
            .expect("complete changed-path census");
        assert_eq!(complete.len(), 2, "{complete:?}");
        assert!(
            complete.iter().any(|path| path == "before.txt"),
            "{complete:?}"
        );
        assert!(
            complete.iter().any(|path| path == "after.txt"),
            "{complete:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn strict_path_evidence_preserves_newline_names_from_real_git() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        run(root, &["init", "-q", "-b", "main"]);
        let path = "tracked\nname.txt";
        std::fs::write(root.join(path), "before\n").expect("write base");
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "base"]);
        let base = run(root, &["rev-parse", "HEAD"]);

        run(root, &["switch", "-q", "-c", "session"]);
        std::fs::write(root.join(path), "after\n").expect("modify newline path");
        run(root, &["commit", "-qam", "change newline path"]);
        let head = run(root, &["rev-parse", "HEAD"]);

        let repo = GitRepo::discover(root).expect("repo");
        let changed = repo.changed_between(&base, &head).expect("changed paths");
        assert_eq!(changed, vec![path]);
        assert!(
            !repo
                .paths_equal(&base, &head, &changed)
                .expect("path comparison")
        );
    }

    #[cfg(unix)]
    #[test]
    fn strict_path_evidence_refuses_non_utf8_names_from_real_git() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        run(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("base.txt"), "base\n").expect("write base");
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "base"]);
        let base = run(root, &["rev-parse", "HEAD"]);

        run(root, &["switch", "-q", "-c", "session"]);
        let Some(_path) = aethyme_testkit::filesystem::write_non_utf8_file(
            root,
            b"invalid-\xff-name.txt",
            b"tracked\n",
        )
        .expect("write invalid UTF-8 path") else {
            return;
        };
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", "add non-UTF-8 path"]);
        let head = run(root, &["rev-parse", "HEAD"]);

        let repo = GitRepo::discover(root).expect("repo");
        assert!(matches!(
            repo.changed_between(&base, &head),
            Err(GitError::UntrustedOutput { .. })
        ));
    }
}

#[cfg(test)]
mod graph_snapshot_tests {
    use super::*;

    #[test]
    fn graph_environment_preflight_refuses_routing_history_but_allows_scoped_settings() {
        for key in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_OBJECT_DIRECTORY_RELATIVE",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_NAMESPACE",
            "GIT_REPLACE_REF_BASE",
            "GIT_GRAFT_FILE",
            "GIT_SHALLOW_FILE",
            "GIT_CEILING_DIRECTORIES",
            "GIT_DISCOVERY_ACROSS_FILESYSTEM",
            "GIT_PREFIX",
        ] {
            assert!(
                unsafe_graph_git_environment_key(std::ffi::OsStr::new(key)),
                "{key}"
            );
        }
        for key in [
            "GIT_CONFIG",
            "GIT_CONFIG_SYSTEM",
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_KEY_17",
            "GIT_CONFIG_VALUE_17",
            "GIT_EXEC_PATH",
            "GIT_TEMPLATE_DIR",
            "GIT_CONFIG_NOSYSTEM",
            "GIT_ATTR_NOSYSTEM",
            "GIT_TRACE2_EVENT",
            "GIT_TRACE_SETUP",
            "GIT_CURL_VERBOSE",
            "GIT_PAGER",
            "GIT_EXTERNAL_DIFF",
            "GIT_NO_REPLACE_OBJECTS",
            "HOME",
            "NOT_GIT_DIR",
            "PATH",
        ] {
            assert!(
                !unsafe_graph_git_environment_key(std::ffi::OsStr::new(key)),
                "{key}"
            );
        }
        assert!(is_git_environment_key(std::ffi::OsStr::new(
            "GIT_CONFIG_COUNT"
        )));
        assert!(!is_git_environment_key(std::ffi::OsStr::new("PATH")));
    }

    #[test]
    fn session_commit_environment_preflight_refuses_routing_and_config_overrides() {
        for key in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_NAMESPACE",
            "GIT_PREFIX",
            "GIT_CONFIG",
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_SYSTEM",
            "GIT_CONFIG_NOSYSTEM",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_KEY_0",
            "GIT_CONFIG_VALUE_0",
            "GIT_EXEC_PATH",
        ] {
            assert!(
                unsafe_session_commit_git_environment_key(std::ffi::OsStr::new(key)),
                "{key}"
            );
        }
        for key in [
            "GIT_AUTHOR_NAME",
            "GIT_AUTHOR_EMAIL",
            "GIT_COMMITTER_NAME",
            "GIT_COMMITTER_EMAIL",
            "GIT_EDITOR",
            "GIT_PAGER",
            "GIT_TRACE2_EVENT",
            "HOME",
            "PATH",
        ] {
            assert!(
                !unsafe_session_commit_git_environment_key(std::ffi::OsStr::new(key)),
                "{key}"
            );
        }
    }

    #[test]
    fn graph_inventory_counts_directories_and_unusual_paths() {
        let oid = "a".repeat(40);
        let input = format!(
            "040000 tree {oid}       -\tnested\0\
            100644 blob {oid}       1\tnested/a\tnewline\n.txt\0\
            120000 blob {oid}       7\tlink\0"
        );
        assert_eq!(
            parse_graph_snapshot_inventory(input.as_bytes()).unwrap(),
            (3 * 4096, 4)
        );
        assert_eq!(parse_graph_snapshot_inventory(b"").unwrap(), (0, 1));
        let sha256_oid = "b".repeat(64);
        assert_eq!(graph_snapshot_object_format(&oid).unwrap(), "sha1");
        assert_eq!(graph_snapshot_object_format(&sha256_oid).unwrap(), "sha256");
        let sha256_row = format!("100644 blob {sha256_oid} 1\tfile\0");
        assert_eq!(
            parse_graph_snapshot_inventory(sha256_row.as_bytes()).unwrap(),
            (4096, 2)
        );
        assert!(graph_snapshot_object_format("HEAD").is_err());
        assert!(graph_snapshot_object_format(&"a".repeat(41)).is_err());
    }

    #[test]
    fn graph_inventory_refuses_unknown_incomplete_and_oversized_inputs() {
        let oid = "a".repeat(40);
        for input in [
            format!("100644 blob {oid} 1\tfile"),
            format!("100644 blob {oid} -\tfile\0"),
            format!("160000 commit {oid} -\tsubmodule\0"),
            format!("100644 blob {oid} 2147483649\tfile\0"),
            format!("100644 blob {oid} 18446744073709551615\tfile\0"),
            format!("100644 blob {oid} 1\t\0"),
        ] {
            assert!(
                parse_graph_snapshot_inventory(input.as_bytes()).is_err(),
                "{input:?}"
            );
        }
        let row = format!("100644 blob {oid} 0\tfile\0");
        assert!(parse_graph_snapshot_inventory(row.repeat(100_000).as_bytes()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn isolated_graph_checkout_scrubs_foreign_metadata_and_filters() {
        const CHILD: &str = "AETHYME_GRAPH_SNAPSHOT_TEST_CHILD";
        const ROOT: &str = "AETHYME_GRAPH_SNAPSHOT_TEST_ROOT";
        const TEST: &str = "git::graph_snapshot_tests::isolated_graph_checkout_scrubs_foreign_metadata_and_filters";
        if let Some(mode) = std::env::var_os(CHILD) {
            let mode = mode.to_string_lossy();
            let root = PathBuf::from(std::env::var_os(ROOT).unwrap());
            let source = GitRepo {
                root: root.join("source"),
            };
            let commit = std::env::var("AETHYME_GRAPH_SNAPSHOT_COMMIT").unwrap();
            let disabled_commit = std::env::var("AETHYME_GRAPH_SNAPSHOT_DISABLED_COMMIT").unwrap();
            let global_filter_hit = root.join("global-filter-invoked");
            let counted_filter_hit = root.join("counted-filter-invoked");
            let trace_file = root.join("trace2.json");
            if mode == "filter" {
                // Benign configuration, clean-filter, pager, and trace
                // variables are accepted at the graph boundary. Git commands
                // inside that boundary must still ignore all of them.
                assert!(!graph_verification_git_enabled());
                assert_eq!(
                    crate::graph_integrity::load_graph_policy_at_commit(&source, &disabled_commit)
                        .unwrap(),
                    aethyme_graph_storage::GraphIntegrityPolicy::default()
                );
                assert_eq!(
                    crate::graph_integrity::verify_disposable_checkout(
                        &source,
                        &aethyme_graph_storage::GraphIntegrityPolicy::default()
                    )
                    .status,
                    crate::graph_integrity::GraphIntegrityStatus::Disabled,
                    "safe Git configuration must not refuse the disabled fast path"
                );
                assert!(
                    !graph_verification_git_enabled(),
                    "graph-policy read leaked its scoped Git guard"
                );
                assert!(
                    graph_verification_environment_refusal().is_none(),
                    "safe Git configuration was treated as repository redirection"
                );
                assert!(
                    !global_filter_hit.exists(),
                    "graph-policy read or disabled fast path ran the HOME clean filter"
                );
                assert!(
                    !counted_filter_hit.exists(),
                    "graph-policy read or disabled fast path ran the GIT_CONFIG_COUNT clean filter"
                );
                assert!(
                    !trace_file.exists(),
                    "initial Git program resolution honored inherited GIT_TRACE2_EVENT"
                );

                // The ordinary path sees both HOME's global clean filter and
                // the GIT_CONFIG_COUNT filter, and emits trace output. The
                // graph scope suppresses them for the exact snapshot, then
                // restores ordinary behavior.
                source.working_tree_hash().unwrap();
                assert!(
                    global_filter_hit.is_file(),
                    "global clean filter did not execute"
                );
                assert!(
                    counted_filter_hit.is_file(),
                    "GIT_CONFIG_COUNT filter did not execute"
                );
                assert!(trace_file.is_file(), "GIT_TRACE2_EVENT did not execute");
                std::fs::remove_file(&global_filter_hit).unwrap();
                std::fs::remove_file(&counted_filter_hit).unwrap();
                std::fs::remove_file(&trace_file).unwrap();
                let expected_tree = source.commit_tree_id(&commit).unwrap();
                if trace_file.exists() {
                    std::fs::remove_file(&trace_file).unwrap();
                }
                {
                    let _graph_environment = graph_verification_git_guard();
                    let destination = root.join("isolated");
                    let isolated = source.isolated_checkout_at(&destination, &commit).unwrap();
                    assert_eq!(isolated.root(), destination.canonicalize().unwrap());
                    assert_eq!(isolated.working_tree_hash().unwrap(), expected_tree);
                    std::fs::write(destination.join("payload.txt"), "isolated dirty bytes\n")
                        .unwrap();
                    isolated.working_tree_hash().unwrap();
                    assert!(
                        !global_filter_hit.exists() && !counted_filter_hit.exists(),
                        "a clean filter executed inside graph scope"
                    );
                    assert!(
                        !trace_file.exists(),
                        "Git trace was written inside graph scope"
                    );
                }
                std::fs::write(source.root.join("payload.txt"), "after graph scope\n").unwrap();
                std::fs::write(source.root.join("counted.bin"), "after graph scope\n").unwrap();
                source.working_tree_hash().unwrap();
                assert!(
                    global_filter_hit.is_file() && counted_filter_hit.is_file(),
                    "ordinary Git filter configuration was not restored"
                );
                assert!(
                    trace_file.is_file(),
                    "ordinary Git tracing was not restored"
                );
                return;
            }
            assert_eq!(mode, "hostile");
            let foreign = root.join("foreign/.git");
            let source_before = metadata_bytes(&source.root.join(".git"));
            let foreign_before = metadata_bytes(&foreign);
            assert!(
                graph_verification_environment_refusal().is_some(),
                "an unguarded graph entrypoint must refuse inherited repository selectors"
            );
            {
                let _guard = graph_verification_git_guard();
                assert!(graph_verification_git_enabled());
                assert!(
                    graph_verification_environment_refusal().is_none(),
                    "the active isolating guard must permit its own Git commands"
                );
                let other_thread_refusal =
                    std::thread::spawn(graph_verification_environment_refusal)
                        .join()
                        .unwrap();
                assert!(
                    other_thread_refusal.is_some(),
                    "the isolating guard must not change refusal in another thread"
                );
            }
            assert!(
                !graph_verification_git_enabled(),
                "dropping the isolating guard must restore its prior scope"
            );
            assert!(
                graph_verification_environment_refusal().is_some(),
                "dropping the isolating guard must restore refusal of inherited selectors"
            );
            // This source commit has no graph policy, and would otherwise
            // resolve to the disabled default. An inherited redirect must be
            // refused before reading that authoritative config from another
            // repository.
            let policy_error =
                crate::graph_integrity::load_graph_policy_at_commit(&source, &commit)
                    .expect_err("inherited Git redirection must block policy reads");
            let policy_error = policy_error.to_string();
            assert!(
                policy_error.contains("refuses inherited Git routing/history overrides"),
                "unexpected policy refusal: {policy_error}"
            );
            assert!(
                !policy_error.contains(&foreign.to_string_lossy().to_string()),
                "policy refusal exposed an inherited Git environment value"
            );
            assert!(
                !graph_verification_git_enabled(),
                "refused graph-policy read changed the scoped Git guard"
            );
            let policy = aethyme_graph_storage::GraphIntegrityPolicy::parse(
                "[graph]\nauthority = 'committed_fragments'\nrepository = 'fixture'\n",
            )
            .unwrap();
            let root_plan = crate::broker::lifecycle::plan_worktree_root_for(
                &source.root,
                Some(&source.root.join(".git")),
                Some(&root.join("worktrees")),
            );
            let outcomes = [
                crate::graph_integrity::verify_disposable_checkout(&source, &policy),
                crate::graph_integrity::verify_checkout_without_mutation(
                    &source.root,
                    &source,
                    &policy,
                )
                .unwrap(),
                crate::graph_integrity::verify_checkout_without_mutation_with_worktree_root_plan(
                    &source.root,
                    &source,
                    &policy,
                    &root_plan,
                )
                .unwrap(),
                crate::graph_integrity::verify_commit_for_advice_with_worktree_root_plan(
                    &source.root,
                    &source,
                    &commit,
                    &root_plan,
                )
                .unwrap(),
            ];
            for outcome in outcomes {
                assert_eq!(
                    outcome.status,
                    crate::graph_integrity::GraphIntegrityStatus::Error
                );
                assert!(
                    outcome.tree_hash.is_empty(),
                    "Git work ran before context refusal: {outcome:?}"
                );
                assert!(
                    outcome
                        .reason
                        .contains("refuses inherited Git routing/history overrides")
                );
            }
            assert_eq!(metadata_bytes(&foreign), foreign_before);
            assert_eq!(metadata_bytes(&source.root.join(".git")), source_before);
            assert!(!root.join("worktrees").exists());
            return;
        }
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().canonicalize().unwrap();
        for name in ["source", "foreign"] {
            let path = root.join(name);
            std::fs::create_dir(&path).unwrap();
            run_isolated_graph_git(&path, &["init", "--quiet", "--template=", "-b", "main"])
                .unwrap();
            let content = if name == "source" {
                "original content\n"
            } else {
                "foreign content\n"
            };
            std::fs::write(path.join("payload.txt"), content).unwrap();
            if name == "source" {
                std::fs::write(
                    path.join(".gitattributes"),
                    "*.txt filter=aethyme_snapshot_global\n*.bin filter=aethyme_snapshot_count\n",
                )
                .unwrap();
                std::fs::write(path.join("counted.bin"), "counted original content\n").unwrap();
            }
            run_isolated_graph_git(&path, &["add", "--all"]).unwrap();
            run_isolated_graph_git(
                &path,
                &[
                    "-c",
                    "user.name=Snapshot Test",
                    "-c",
                    "user.email=snapshot@example.invalid",
                    "commit",
                    "--quiet",
                    "-m",
                    "fixture",
                ],
            )
            .unwrap();
        }
        let disabled_commit = String::from_utf8(
            run_isolated_graph_git(&root.join("source"), &["rev-parse", "HEAD"]).unwrap(),
        )
        .unwrap();
        std::fs::create_dir_all(root.join("source/.aethyme")).unwrap();
        std::fs::write(
            root.join("source/.aethyme/config.toml"),
            "[graph]\nauthority = 'committed_fragments'\nrepository = 'fixture'\n",
        )
        .unwrap();
        run_isolated_graph_git(&root.join("source"), &["add", "--all"]).unwrap();
        run_isolated_graph_git(
            &root.join("source"),
            &[
                "-c",
                "user.name=Snapshot Test",
                "-c",
                "user.email=snapshot@example.invalid",
                "commit",
                "--quiet",
                "-m",
                "enable graph policy",
            ],
        )
        .unwrap();
        let commit = String::from_utf8(
            run_isolated_graph_git(&root.join("source"), &["rev-parse", "HEAD"]).unwrap(),
        )
        .unwrap();
        std::fs::write(root.join("source/payload.txt"), "working tree content\n").unwrap();
        std::fs::write(root.join("source/counted.bin"), "working tree content\n").unwrap();
        let config = root.join(".gitconfig");
        run_isolated_graph_git(
            &root,
            &[
                "config",
                "--file",
                config.to_str().unwrap(),
                "filter.aethyme_snapshot_global.clean",
                "touch \"$AETHYME_GRAPH_FILTER_HIT\"; cat",
            ],
        )
        .unwrap();

        let run_child = |mode: &str, hostile_git_env: bool| {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args(["--exact", TEST, "--nocapture"])
                .env(CHILD, mode)
                .env(ROOT, &root)
                .env("HOME", &root)
                .env("AETHYME_GRAPH_SNAPSHOT_COMMIT", commit.trim())
                .env(
                    "AETHYME_GRAPH_SNAPSHOT_DISABLED_COMMIT",
                    disabled_commit.trim(),
                )
                .env(
                    "AETHYME_GRAPH_FILTER_HIT",
                    root.join("global-filter-invoked"),
                )
                .env(
                    "AETHYME_GRAPH_COUNT_FILTER_HIT",
                    root.join("counted-filter-invoked"),
                );
            for (key, _) in std::env::vars_os() {
                if is_git_environment_key(&key) {
                    command.env_remove(key);
                }
            }
            if !hostile_git_env {
                command
                    .env("GIT_CONFIG_GLOBAL", &config)
                    .env("GIT_CONFIG_COUNT", "1")
                    .env("GIT_CONFIG_KEY_0", "filter.aethyme_snapshot_count.clean")
                    .env(
                        "GIT_CONFIG_VALUE_0",
                        "touch \"$AETHYME_GRAPH_COUNT_FILTER_HIT\"; cat",
                    )
                    .env("GIT_TRACE2_EVENT", root.join("trace2.json"))
                    .env("GIT_PAGER", "cat");
            }
            if hostile_git_env {
                command
                    .env("GIT_DIR", root.join("foreign/.git"))
                    .env("GIT_COMMON_DIR", root.join("foreign/.git"))
                    .env("GIT_WORK_TREE", root.join("foreign"))
                    .env("GIT_INDEX_FILE", root.join("foreign/.git/index"))
                    .env("GIT_OBJECT_DIRECTORY", root.join("foreign/.git/objects"))
                    .env(
                        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
                        root.join("foreign/.git/objects"),
                    )
                    .env("GIT_SHALLOW_FILE", root.join("foreign/.git/shallow"))
                    .env("GIT_GRAFT_FILE", root.join("foreign/.git/info/grafts"))
                    .env("GIT_CONFIG_COUNT", "1")
                    .env("GIT_CONFIG_KEY_0", "filter.aethyme_snapshot_global.clean")
                    .env(
                        "GIT_CONFIG_VALUE_0",
                        "touch \"$AETHYME_GRAPH_FILTER_HIT\"; cat",
                    );
            }
            match crate::bounded_output::output_limited(
                &mut command,
                Duration::from_secs(30),
                1024 * 1024,
            )
            .unwrap()
            {
                crate::bounded_output::LimitedOutput::Completed(output) => assert!(
                    output.status.success(),
                    "stdout: {}\nstderr: {}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                ),
                other => panic!("isolated graph child did not complete: {other:?}"),
            }
        };
        // Each child starts with an unused Git-program OnceLock, so the
        // injected trace variable reaches the candidate probe itself before
        // graph-command isolation is configured.
        run_child("filter", false);
        run_child("hostile", true);
    }

    #[cfg(unix)]
    fn metadata_bytes(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(root: &Path, path: &Path, rows: &mut Vec<(PathBuf, Vec<u8>)>) {
            let metadata = std::fs::symlink_metadata(path).unwrap();
            if metadata.is_dir() {
                for entry in std::fs::read_dir(path).unwrap() {
                    walk(root, &entry.unwrap().path(), rows);
                }
            } else {
                assert!(metadata.is_file() && metadata.len() <= 1024 * 1024);
                assert!(rows.len() < 500);
                rows.push((
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    std::fs::read(path).unwrap(),
                ));
            }
        }
        let mut rows = Vec::new();
        walk(root, root, &mut rows);
        rows.sort();
        rows
    }
}

#[cfg(test)]
mod object_batch_bound_tests {
    use super::*;

    #[test]
    fn object_query_byte_limit_includes_path_and_delimiters_before_staging() {
        let queries = [("rev", "path")];
        let deadline = Instant::now() + Duration::from_secs(5);

        assert_eq!(
            checked_git_batch_check_input_len(&queries, 9, deadline).unwrap(),
            9
        );
        assert!(matches!(
            checked_git_batch_check_input_len(&queries, 8, deadline),
            Err(GitBatchInputError::TooLarge)
        ));
    }

    #[test]
    fn object_query_count_is_refused_before_repo_access() {
        let root = tempfile::tempdir().unwrap();
        let repo = GitRepo {
            root: root.path().to_path_buf(),
        };
        let queries = vec![("HEAD", "file.txt"); MAX_GIT_BATCH_QUERY_COUNT + 1];

        let error = repo.objects_at_many(&queries).unwrap_err();

        assert!(matches!(
            error,
            GitError::Git { ref stderr, .. }
                if stderr.contains("exceeded 100000 queries")
        ));
    }

    #[test]
    fn oversized_newline_object_path_is_refused_before_git() {
        let root = tempfile::tempdir().unwrap();
        let repo = GitRepo {
            root: root.path().to_path_buf(),
        };
        let path = format!("line\nbreak{}", "x".repeat(MAX_GIT_BATCH_INPUT_BYTES));
        let queries = [("HEAD", path.as_str())];

        let error = repo.objects_at_many(&queries).unwrap_err();

        assert!(matches!(
            error,
            GitError::Git { ref stderr, .. }
                if stderr.contains("input exceeded 16777216 bytes")
        ));
    }

    #[test]
    fn object_query_observes_an_expired_deadline_as_unknown() {
        let root = tempfile::tempdir().unwrap();
        let repo = GitRepo {
            root: root.path().to_path_buf(),
        };
        let deadline = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        let _git_deadline = limit_git_until(deadline);

        let error = repo.objects_at_many(&[("HEAD", "file.txt")]).unwrap_err();

        assert!(matches!(
            error,
            GitError::TimedOut { ref args, .. } if args.contains("cat-file")
        ));
    }
}

#[cfg(test)]
mod seeded_tree_hash_tests {
    use super::{GitRepo, SeedFallback};
    use std::path::{Path, PathBuf};
    use std::time::SystemTime;

    fn git(root: &Path, args: &[&str]) {
        super::run_isolated_graph_git(root, args)
            .unwrap_or_else(|error| panic!("git {}: {error}", args.join(" ")));
    }

    /// A repository and a slot checked out from its HEAD, as submit does.
    struct Slot {
        _holder: tempfile::TempDir,
        repo: GitRepo,
        slot: GitRepo,
    }

    impl Slot {
        fn new(attributes: Option<&str>) -> Self {
            let holder = tempfile::tempdir().unwrap();
            let root = holder.path().join("repository");
            std::fs::create_dir_all(root.join("dir")).unwrap();
            git(&root, &["init", "-q", "-b", "main"]);
            git(&root, &["config", "user.name", "Seeded hash test"]);
            git(&root, &["config", "user.email", "seeded@example.invalid"]);
            std::fs::write(root.join("a.txt"), "alpha\n").unwrap();
            std::fs::write(root.join("dir/b.txt"), "bravo\n").unwrap();
            std::fs::write(root.join("crlf.txt"), "one\r\ntwo\r\n").unwrap();
            if let Some(attributes) = attributes {
                std::fs::write(root.join(".gitattributes"), attributes).unwrap();
            }
            git(&root, &["add", "-A"]);
            git(&root, &["commit", "-qm", "initial"]);
            let repo = GitRepo::discover(&root).unwrap();
            let head = repo.head_commit().unwrap();
            let slot = repo
                .worktree_add_detached(&holder.path().join("slot"), &head)
                .unwrap();
            Self {
                _holder: holder,
                repo,
                slot,
            }
        }

        fn path(&self, relative: &str) -> PathBuf {
            self.slot.root().join(relative)
        }

        fn seeded(&self) -> Result<String, SeedFallback> {
            let mut quiescent = true;
            self.slot.seeded_working_tree_hash(&mut quiescent)
        }

        fn full(&self) -> String {
            self.slot.working_tree_hash().unwrap()
        }

        /// The seeded shortcut answered, and with the full hash's tree.
        fn assert_seeded_matches(&self, case: &str) -> String {
            let full = self.full();
            assert_eq!(self.seeded(), Ok(full.clone()), "{case}");
            let public = self
                .slot
                .working_tree_hash_observation_for_fresh_checkout()
                .result
                .unwrap();
            assert_eq!(public, full, "{case}");
            full
        }

        /// The shortcut declined for `reason`, and the public call still
        /// returns the full hash.
        fn assert_falls_back(&self, reason: SeedFallback) {
            assert_eq!(self.seeded(), Err(reason));
            let public = self
                .slot
                .working_tree_hash_observation_for_fresh_checkout()
                .result
                .unwrap();
            assert_eq!(public, self.full());
        }

        fn index_modified(&self) -> SystemTime {
            let index =
                super::run_git(self.slot.root(), &["rev-parse", "--git-path", "index"]).unwrap();
            let index = PathBuf::from(index.trim());
            let index = if index.is_absolute() {
                index
            } else {
                self.slot.root().join(index)
            };
            std::fs::metadata(index).unwrap().modified().unwrap()
        }
    }

    fn set_modified(path: &Path, time: SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }

    #[test]
    fn a_fresh_slot_hashes_to_the_commit_tree() {
        let slot = Slot::new(None);
        let tree = slot.assert_seeded_matches("fresh slot");
        let head = slot.repo.head_commit().unwrap();
        assert_eq!(tree, slot.repo.commit_tree_id(&head).unwrap());
    }

    #[test]
    fn a_tracked_file_modified_after_checkout_is_hashed() {
        let slot = Slot::new(None);
        let fresh = slot.full();
        std::fs::write(slot.path("a.txt"), "alpha, longer now\n").unwrap();
        let changed = slot.assert_seeded_matches("modified file");
        assert_ne!(changed, fresh);
    }

    #[test]
    fn an_untracked_file_added_after_checkout_is_hashed() {
        let slot = Slot::new(None);
        let fresh = slot.full();
        std::fs::write(slot.path("dir/new.txt"), "new\n").unwrap();
        assert_ne!(slot.assert_seeded_matches("untracked file"), fresh);
    }

    #[test]
    fn a_deleted_tracked_file_is_hashed() {
        let slot = Slot::new(None);
        let fresh = slot.full();
        std::fs::remove_file(slot.path("dir/b.txt")).unwrap();
        assert_ne!(slot.assert_seeded_matches("deleted file"), fresh);
    }

    #[test]
    fn a_same_size_change_in_the_same_second_is_hashed() {
        let slot = Slot::new(None);
        let fresh = slot.full();
        let original = std::fs::metadata(slot.path("a.txt"))
            .unwrap()
            .modified()
            .unwrap();
        // Same size, and the modification time put back: only the inode
        // change time and the racy-clean rule can tell.
        std::fs::write(slot.path("a.txt"), "ALPHA\n").unwrap();
        set_modified(&slot.path("a.txt"), original);
        assert_ne!(slot.assert_seeded_matches("same size, same mtime"), fresh);

        // Same size, with the modification time equal to the index's: a
        // racily clean entry, which Git must re-read.
        std::fs::write(slot.path("dir/b.txt"), "BRAVO\n").unwrap();
        set_modified(&slot.path("dir/b.txt"), slot.index_modified());
        slot.assert_seeded_matches("same size, mtime of the index");
    }

    #[test]
    fn the_index_copy_keeps_the_original_timestamp() {
        let holder = tempfile::tempdir().unwrap();
        let original = holder.path().join("index");
        let copy = holder.path().join("copy");
        std::fs::write(&original, b"DIRC index bytes").unwrap();
        // An old timestamp with a sub-second part, unlike the copy's own.
        let stamp = SystemTime::UNIX_EPOCH + std::time::Duration::new(1_700_000_000, 123_456_789);
        set_modified(&original, stamp);
        let original_time = std::fs::metadata(&original).unwrap().modified().unwrap();
        super::copy_index_with_its_timestamp(&original, &copy).unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), b"DIRC index bytes");
        let copy_time = std::fs::metadata(&copy).unwrap().modified().unwrap();
        // Equal to the precision the file system keeps, and never later.
        assert!(
            copy_time <= original_time,
            "{copy_time:?} > {original_time:?}"
        );
        assert_eq!(copy_time, original_time);
    }

    #[test]
    fn an_edit_in_the_index_write_second_is_hashed() {
        // On a file system with sub-second timestamps the changed inode time
        // also reveals this edit, so the timestamp guard is pinned by the
        // copy test above; this one checks the end-to-end outcome.
        let slot = Slot::new(None);
        let fresh = slot.full();
        let path = slot.path("a.txt");
        let original = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&path, "ALPHA\n").unwrap();
        set_modified(&path, original);
        let written = slot.index_modified();
        while SystemTime::now()
            .duration_since(written)
            .is_ok_and(|elapsed| elapsed < std::time::Duration::from_millis(1100))
        {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_ne!(
            slot.assert_seeded_matches("edit in the index-write second"),
            fresh
        );
    }

    #[test]
    fn staged_content_is_put_back_and_matches_the_full_hash() {
        let slot = Slot::new(None);
        let fresh = slot.full();
        std::fs::write(slot.path("a.txt"), "staged\n").unwrap();
        git(slot.slot.root(), &["add", "a.txt"]);
        // Staged edit, then the working file edited again.
        std::fs::write(slot.path("a.txt"), "staged and then more\n").unwrap();
        assert_ne!(slot.assert_seeded_matches("staged then edited"), fresh);
        // Staged edit, working file back to HEAD's content.
        std::fs::write(slot.path("a.txt"), "alpha\n").unwrap();
        assert_eq!(slot.assert_seeded_matches("staged then reverted"), fresh);
    }

    #[test]
    fn staged_additions_removals_renames_and_modes_match_the_full_hash() {
        let slot = Slot::new(None);
        let root = slot.slot.root();

        // A new file, staged.
        std::fs::write(slot.path("dir/added.txt"), "added\n").unwrap();
        git(root, &["add", "dir/added.txt"]);
        slot.assert_seeded_matches("staged addition");
        // ... and then deleted from the working tree.
        std::fs::remove_file(slot.path("dir/added.txt")).unwrap();
        slot.assert_seeded_matches("staged addition, file deleted");

        // Removed from the index but kept on disk (becomes untracked).
        git(root, &["rm", "-q", "--cached", "dir/b.txt"]);
        slot.assert_seeded_matches("staged removal, file kept");
        // Removed from both.
        std::fs::remove_file(slot.path("dir/b.txt")).unwrap();
        slot.assert_seeded_matches("staged removal, file deleted");

        // A staged rename with an edit.
        git(root, &["mv", "a.txt", "renamed.txt"]);
        std::fs::write(slot.path("renamed.txt"), "alpha, renamed and edited\n").unwrap();
        slot.assert_seeded_matches("staged rename");

        // Staged mode change.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(slot.path("crlf.txt"))
                .unwrap()
                .permissions();
            let mut changed = mode.clone();
            changed.set_mode(0o755);
            std::fs::set_permissions(slot.path("crlf.txt"), changed).unwrap();
            git(root, &["add", "crlf.txt"]);
            slot.assert_seeded_matches("staged mode change");
            std::fs::set_permissions(slot.path("crlf.txt"), mode).unwrap();
            slot.assert_seeded_matches("staged mode change, reverted on disk");
        }
    }

    #[test]
    fn ignored_files_staged_or_unstaged_match_the_full_hash() {
        let slot = Slot::new(None);
        let root = slot.slot.root();
        let exclude = super::run_git(root, &["rev-parse", "--git-path", "info/exclude"]).unwrap();
        let exclude = root.join(exclude.trim());
        std::fs::create_dir_all(exclude.parent().unwrap()).unwrap();
        std::fs::write(&exclude, "*.log\n").unwrap();
        // Force-added ignored file: the full hash leaves it out.
        std::fs::write(slot.path("forced.log"), "forced\n").unwrap();
        git(root, &["add", "-f", "forced.log"]);
        slot.assert_seeded_matches("force-added ignored file");
        // A tracked file that became ignored and left the index.
        std::fs::write(slot.path("dir/tracked.log"), "tracked\n").unwrap();
        git(root, &["add", "-f", "dir/tracked.log"]);
        git(root, &["commit", "-qm", "track a log"]);
        git(root, &["rm", "-q", "--cached", "dir/tracked.log"]);
        slot.assert_seeded_matches("ignored file removed from the index");
    }

    #[test]
    fn intent_to_add_and_type_changes_match_the_full_hash() {
        let slot = Slot::new(None);
        let root = slot.slot.root();
        std::fs::write(slot.path("dir/intent.txt"), "intent\n").unwrap();
        git(root, &["add", "-N", "dir/intent.txt"]);
        slot.assert_seeded_matches("intent to add");
        #[cfg(unix)]
        {
            std::fs::remove_file(slot.path("a.txt")).unwrap();
            std::os::unix::fs::symlink("dir/b.txt", slot.path("a.txt")).unwrap();
            slot.assert_seeded_matches("file replaced by a symlink");
            git(root, &["add", "a.txt"]);
            slot.assert_seeded_matches("staged type change");
        }
    }

    #[test]
    fn an_unmerged_index_falls_back_to_the_full_hash() {
        let slot = Slot::new(None);
        let root = slot.slot.root();
        git(root, &["checkout", "-q", "-b", "side"]);
        std::fs::write(slot.path("a.txt"), "side\n").unwrap();
        git(root, &["commit", "-qam", "side"]);
        git(root, &["checkout", "-q", "-b", "other", "HEAD~1"]);
        std::fs::write(slot.path("a.txt"), "other\n").unwrap();
        git(root, &["commit", "-qam", "other"]);
        let merge = super::run_isolated_graph_git(root, &["merge", "side"]);
        assert!(merge.is_err(), "the merge must conflict");
        let seeded = slot.seeded();
        assert!(seeded.is_err(), "{seeded:?}");
        let public = slot
            .slot
            .working_tree_hash_observation_for_fresh_checkout()
            .result
            .unwrap();
        assert_eq!(public, slot.full());
    }

    #[test]
    fn an_expired_deadline_makes_the_attribute_check_fall_back() {
        let slot = Slot::new(None);
        let index = slot.slot.root().join(
            super::run_git(slot.slot.root(), &["rev-parse", "--git-path", "index"])
                .unwrap()
                .trim(),
        );
        let paths = b"a.txt\0";
        let index = index.to_string_lossy().into_owned();
        assert_eq!(
            super::attributes_convert_content(slot.slot.root(), &index, paths),
            Ok(false)
        );
        let past = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(1))
            .unwrap();
        let _deadline = super::limit_git_until(past);
        assert_eq!(
            super::attributes_convert_content(slot.slot.root(), &index, paths),
            Err(SeedFallback::GitFailed)
        );
    }

    #[test]
    fn only_file_systems_with_real_ctime_and_inode_are_trusted() {
        assert!(!super::filesystem_keeps_ctime_and_inode(Path::new(
            "/nonexistent/aethyme/path"
        )));
        #[cfg(target_os = "macos")]
        {
            // The system volume is APFS.
            assert!(super::filesystem_keeps_ctime_and_inode(Path::new("/usr")));
        }
        assert_eq!(
            SeedFallback::FsUntrusted.counter(),
            "tree_hash_seed_fs_untrusted"
        );
    }

    #[test]
    fn an_assume_unchanged_entry_falls_back_to_the_full_hash() {
        let slot = Slot::new(None);
        git(
            slot.slot.root(),
            &["update-index", "--assume-unchanged", "a.txt"],
        );
        std::fs::write(slot.path("a.txt"), "hidden from status\n").unwrap();
        slot.assert_falls_back(SeedFallback::EntryFlags);
    }

    #[test]
    fn content_converting_attributes_fall_back_to_the_full_hash() {
        // The committed CRLF blob re-hashes to an LF blob through `text`.
        let slot = Slot::new(Some("*.txt text=auto\n"));
        slot.assert_falls_back(SeedFallback::ContentConversion);
        let slot = Slot::new(Some("*.txt filter=anything\n"));
        slot.assert_falls_back(SeedFallback::ContentConversion);
    }

    #[test]
    fn attributes_that_convert_nothing_keep_the_shortcut() {
        let slot = Slot::new(Some("*.json merge=union\n*.png binary\n*.txt -text\n"));
        slot.assert_seeded_matches("merge and unset attributes only");
    }
}

#[cfg(test)]
mod working_tree_hash_runtime_path_tests {
    use super::GitRepo;
    use std::path::Path;

    fn git(root: &Path, args: &[&str]) {
        super::run_isolated_graph_git(root, args)
            .unwrap_or_else(|error| panic!("git {}: {error}", args.join(" ")));
    }

    fn repository() -> (tempfile::TempDir, GitRepo) {
        let root = tempfile::tempdir().unwrap();
        git(root.path(), &["init", "-q", "-b", "main"]);
        git(
            root.path(),
            &["config", "user.name", "Working tree hash test"],
        );
        git(
            root.path(),
            &["config", "user.email", "working-tree-hash@example.invalid"],
        );
        std::fs::write(root.path().join("tracked.txt"), "baseline\n").unwrap();
        git(root.path(), &["add", "tracked.txt"]);
        git(root.path(), &["commit", "-qm", "initial"]);
        let repo = GitRepo::discover(root.path()).unwrap();
        (root, repo)
    }

    fn write(root: &Path, relative: &str, contents: &str) {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    #[test]
    fn working_tree_hash_omits_untracked_runtime_but_keeps_other_untracked_files() {
        let (root, repo) = repository();
        let baseline = repo.working_tree_hash().unwrap();

        // A directory rule does not classify a same-named standalone file.
        write(root.path(), ".aethyme/run", "ordinary file\n");
        assert_ne!(repo.working_tree_hash().unwrap(), baseline);
        std::fs::remove_file(root.path().join(".aethyme/run")).unwrap();
        assert_eq!(repo.working_tree_hash().unwrap(), baseline);

        write(root.path(), ".aethyme/run/worker.json", "marker\n");
        write(root.path(), ".aethyme/logs/worker.log", "log\n");
        write(root.path(), ".aethyme/gc.lock", "lock\n");
        write(root.path(), ".aethyme/broker.db-wal", "wal\n");
        write(
            root.path(),
            ".aethyme/broker-action-required.md/child",
            "runtime child\n",
        );
        assert_eq!(repo.working_tree_hash().unwrap(), baseline);

        #[cfg(unix)]
        let pathspec_name = ":(exclude)literal [glob]*.txt";
        #[cfg(not(unix))]
        let pathspec_name = "new-source [literal].txt";
        write(root.path(), pathspec_name, "ordinary untracked content\n");
        assert_ne!(repo.working_tree_hash().unwrap(), baseline);
    }

    #[test]
    fn working_tree_hash_handles_an_ignored_runtime_parent() {
        let (root, repo) = repository();
        write(root.path(), ".gitignore", ".aethyme/\n");
        git(root.path(), &["add", ".gitignore"]);
        git(root.path(), &["commit", "-qm", "ignore runtime root"]);

        let baseline = repo.working_tree_hash().unwrap();
        write(root.path(), ".aethyme/broker.db", "runtime database\n");
        write(root.path(), ".aethyme/run/worker.json", "runtime marker\n");
        write(root.path(), ".aethyme/logs/worker.log", "runtime log\n");

        assert_eq!(repo.working_tree_hash().unwrap(), baseline);
    }

    #[test]
    fn working_tree_hash_keeps_tracked_runtime_edits_in_the_key() {
        let root = tempfile::tempdir().unwrap();
        git(root.path(), &["init", "-q", "-b", "main"]);
        git(
            root.path(),
            &["config", "user.name", "Working tree hash test"],
        );
        git(
            root.path(),
            &["config", "user.email", "working-tree-hash@example.invalid"],
        );
        write(root.path(), ".gitignore", ".aethyme/\n");
        git(root.path(), &["add", ".gitignore"]);
        write(root.path(), ".aethyme/run/tracked-policy.json", "before\n");
        git(
            root.path(),
            &["add", "-f", ".aethyme/run/tracked-policy.json"],
        );
        git(root.path(), &["commit", "-qm", "track runtime policy"]);

        let repo = GitRepo::discover(root.path()).unwrap();
        let baseline = repo.working_tree_hash().unwrap();
        let tracked_policy = root.path().join(".aethyme/run/tracked-policy.json");
        write(root.path(), ".aethyme/run/tracked-policy.json", "after\n");
        assert_ne!(repo.working_tree_hash().unwrap(), baseline);
        std::fs::remove_file(tracked_policy).unwrap();
        assert_ne!(repo.working_tree_hash().unwrap(), baseline);
    }
}

#[cfg(all(test, unix))]
mod working_tree_hash_process_group_tests {
    use super::{GitError, GitRepo, run_isolated_graph_git};
    use std::path::Path;
    use std::time::Duration;

    fn git(root: &Path, args: &[&str]) {
        run_isolated_graph_git(root, args)
            .unwrap_or_else(|error| panic!("git {}: {error}", args.join(" ")));
    }

    fn repository() -> (tempfile::TempDir, GitRepo) {
        let root = tempfile::tempdir().unwrap();
        git(root.path(), &["init", "-q", "-b", "main"]);
        git(
            root.path(),
            &["config", "user.name", "Tree hash group test"],
        );
        git(
            root.path(),
            &["config", "user.email", "tree-hash-group@example.invalid"],
        );
        std::fs::write(root.path().join("tracked.txt"), "baseline\n").unwrap();
        git(root.path(), &["add", "tracked.txt"]);
        git(root.path(), &["commit", "-qm", "initial"]);
        let repo = GitRepo::discover(root.path()).unwrap();
        (root, repo)
    }

    fn configure_clean_filter(root: &Path, script: &str) {
        std::fs::write(root.join(".git/clean-filter.sh"), script).unwrap();
        git(
            root,
            &[
                "config",
                "filter.aethyme-test.clean",
                "sh .git/clean-filter.sh",
            ],
        );
        git(root, &["config", "filter.aethyme-test.required", "true"]);
        std::fs::write(
            root.join(".gitattributes"),
            "tracked.txt filter=aethyme-test\n",
        )
        .unwrap();
        std::fs::write(root.join("tracked.txt"), "changed content\n").unwrap();
    }

    #[test]
    fn working_tree_hash_waits_out_a_clean_filter_background_writer() {
        let (root, repo) = repository();
        configure_clean_filter(
            root.path(),
            "#!/bin/sh\ncat >/dev/null\n(sleep 0.5; printf leaked > .git/clean-filter-descendant-ran) </dev/null >/dev/null 2>&1 &\nprintf normalized\n",
        );

        assert!(!repo.working_tree_hash().unwrap().is_empty());
        std::thread::sleep(Duration::from_millis(650));
        assert!(
            !root
                .path()
                .join(".git/clean-filter-descendant-ran")
                .exists(),
            "tree hashing must prove its owned Git process group is quiescent"
        );
    }

    #[test]
    fn working_tree_hash_preserves_a_completed_nonzero_git_error() {
        let (root, repo) = repository();
        configure_clean_filter(
            root.path(),
            "#!/bin/sh\ncat >/dev/null\nprintf filter-failed >&2\nexit 23\n",
        );

        let error = repo.working_tree_hash().unwrap_err();

        assert!(
            matches!(error, GitError::Git { ref args, .. } if args.contains("add")),
            "a completed nonzero Git child keeps the ordinary Git error: {error:?}"
        );
    }
}

#[cfg(test)]
mod config_tree_record_tests {
    use super::*;

    #[test]
    fn checked_tree_records_accept_only_empty_output_or_nonempty_nul_records() {
        let args = ["ls-tree", "-z"];
        assert!(
            GitRepo::strict_config_tree_records(b"", &args)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            GitRepo::strict_config_tree_records(b"entry\0", &args).unwrap(),
            vec![b"entry".as_slice()]
        );

        for malformed in [b"\0".as_slice(), b"entry\0\0", b"\0entry\0"] {
            assert!(
                matches!(
                    GitRepo::strict_config_tree_records(malformed, &args),
                    Err(GitError::UntrustedOutput { .. })
                ),
                "malformed output {malformed:?} must not mean absence"
            );
        }
        assert!(matches!(
            GitRepo::strict_config_tree_records(b"unterminated", &args),
            Err(GitError::UntrustedOutput { .. })
        ));
    }
}

#[cfg(test)]
mod sparse_worktree_tests {
    use super::{GitError, GitRepo};
    use std::path::{Path, PathBuf};

    fn git(root: &Path, args: &[&str]) {
        super::run_isolated_graph_git(root, args)
            .unwrap_or_else(|error| panic!("git {}: {error}", args.join(" ")));
    }

    fn repository() -> (tempfile::TempDir, std::path::PathBuf) {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q", "--template=", "-b", "main"]);
        git(&root, &["config", "user.name", "Sparse checkout test"]);
        git(
            &root,
            &["config", "user.email", "sparse-checkout@example.invalid"],
        );
        std::fs::write(root.join("README.md"), "root file").unwrap();
        for (relative, contents) in [
            ("included/source.rs", "selected source"),
            ("omitted/deep/data.txt", "omitted source proof"),
        ] {
            let path = root.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", "initial"]);
        (fixture, root)
    }

    fn add_git_exclude(root: &Path, pattern: &str) {
        let exclude = PathBuf::from(
            super::run_git(
                root,
                &[
                    "rev-parse",
                    "--path-format=absolute",
                    "--git-path",
                    "info/exclude",
                ],
            )
            .unwrap(),
        );
        std::fs::create_dir_all(exclude.parent().unwrap()).unwrap();
        let mut ignore_rules = std::fs::read(&exclude).unwrap_or_default();
        ignore_rules.extend_from_slice(b"\n");
        ignore_rules.extend_from_slice(pattern.as_bytes());
        ignore_rules.extend_from_slice(b"\n");
        std::fs::write(exclude, ignore_rules).unwrap();
    }

    #[test]
    fn checkout_worker_default_respects_config_and_cpu_limits() {
        assert_eq!(
            super::checkout_worker_default_from_config(
                Err(GitError::Git {
                    args: "config".into(),
                    stderr: String::new(),
                }),
                8
            ),
            Some("checkout.workers=8")
        );
        assert_eq!(
            super::checkout_worker_default_from_config(
                Err(GitError::Git {
                    args: "config".into(),
                    stderr: String::new(),
                }),
                4
            ),
            Some("checkout.workers=4")
        );
        assert_eq!(
            super::checkout_worker_default_from_config(
                Err(GitError::Git {
                    args: "config".into(),
                    stderr: String::new(),
                }),
                2
            ),
            None
        );
        assert_eq!(
            super::checkout_worker_default_from_config(
                Err(GitError::Git {
                    args: "config".into(),
                    stderr: "invalid configuration".into(),
                }),
                8
            ),
            None
        );
        let (_fixture, root) = repository();
        let repo = GitRepo::discover(&root).unwrap();
        // Explicit local settings win regardless of user-global config.
        git(&root, &["config", "checkout.workers", "1"]);
        assert_eq!(repo.checkout_worker_default(8), None);
        assert_eq!(repo.checkout_worker_default(2), None);
        git(&root, &["config", "checkout.workers", "invalid"]);
        assert_eq!(repo.checkout_worker_default(8), None);
    }

    #[test]
    fn detached_checkout_preserves_revision_contents_and_config() {
        let (fixture, root) = repository();
        git(&root, &["config", "checkout.workers", "1"]);
        let repo = GitRepo::discover(&root).unwrap();
        let base = repo.head_commit().unwrap();
        git(&root, &["commit", "--allow-empty", "-qm", "advance"]);
        let path = fixture.path().join("linked/verify slot");
        let checkout = repo.worktree_add_detached(&path, &base).unwrap();
        assert_eq!(checkout.current_branch().unwrap(), "HEAD");
        assert_eq!(checkout.head_commit().unwrap(), base);
        assert_eq!(repo.current_branch().unwrap(), "main");
        assert_eq!(
            std::fs::read_to_string(path.join("omitted/deep/data.txt")).unwrap(),
            "omitted source proof"
        );
        assert!(checkout.dirty_paths().unwrap().is_empty());
        assert_eq!(
            super::run_git(&path, &["config", "--get", "checkout.workers"]).unwrap(),
            "1"
        );
        repo.worktree_remove(&path, false).unwrap();
    }

    #[test]
    fn full_worktree_checkout_preserves_contents_and_config() {
        let (fixture, root) = repository();
        git(&root, &["config", "checkout.workers", "1"]);
        let repo = GitRepo::discover(&root).unwrap();
        let base = repo.head_commit().unwrap();
        let path = fixture.path().join("linked/full");
        let checkout = repo.worktree_add(&path, "agent/full", &base).unwrap();
        assert_eq!(
            std::fs::read_to_string(path.join("included/source.rs")).unwrap(),
            "selected source"
        );
        assert_eq!(
            std::fs::read_to_string(path.join("omitted/deep/data.txt")).unwrap(),
            "omitted source proof"
        );
        assert!(checkout.dirty_paths().unwrap().is_empty());
        assert_eq!(
            super::run_git(&root, &["config", "--get", "checkout.workers"]).unwrap(),
            "1"
        );
        repo.worktree_remove(&path, false).unwrap();
    }

    #[test]
    fn sparse_checkout_keeps_root_files_and_omissions_clean_for_git_status() {
        let (fixture, root) = repository();
        let repo = GitRepo::discover(&root).unwrap();
        let base = repo.head_commit().unwrap();
        let worktree_path = fixture.path().join("linked/sparse");
        let (worktree, fallback) = repo
            .worktree_add_with_sparse_paths(
                &worktree_path,
                "agent/sparse",
                &base,
                &["included".to_string()],
            )
            .unwrap();

        assert!(fallback.is_none(), "sparse mode unexpectedly fell back");
        assert!(worktree_path.join("README.md").is_file());
        assert!(worktree_path.join("included/source.rs").is_file());
        assert!(!worktree_path.join("omitted/deep/data.txt").exists());
        assert!(repo.require_complete_gate_checkout().is_ok());
        let error = worktree
            .require_complete_gate_checkout()
            .unwrap_err()
            .to_string();
        assert!(error.contains("omitted/deep/data.txt"), "{error}");
        assert!(error.contains("complete checkout"), "{error}");
        assert!(worktree.dirty_paths().unwrap().is_empty());
        assert!(
            root.join("omitted/deep/data.txt").is_file(),
            "sparse checkout must not omit files from the primary checkout"
        );
        assert!(repo.dirty_paths().unwrap().is_empty());
        assert_eq!(
            super::run_git(
                &worktree_path,
                &["config", "--bool", "--worktree", "core.sparseCheckout"]
            )
            .unwrap()
            .trim(),
            "true",
            "the sparse setting belongs to the linked worktree"
        );
        assert!(
            matches!(
                super::run_git(
                    &root,
                    &["config", "--bool", "--worktree", "core.sparseCheckout"]
                ),
                Err(GitError::Git { .. })
            ),
            "the primary checkout must not inherit the linked worktree's sparse setting"
        );
        assert_eq!(
            worktree
                .file_at_commit(&base, "omitted/deep/data.txt")
                .unwrap()
                .as_deref(),
            Some("omitted source proof"),
            "commit-backed source reads must still see sparse-omitted files"
        );

        std::fs::write(worktree_path.join("included/source.rs"), "edited").unwrap();
        assert_eq!(
            worktree.dirty_paths().unwrap(),
            vec!["included/source.rs"],
            "sparse omissions must not become deleted paths"
        );
        git(&worktree_path, &["checkout", "--", "included/source.rs"]);
        assert!(worktree.dirty_paths().unwrap().is_empty());
        repo.worktree_remove(&worktree_path, false).unwrap();
    }

    #[test]
    fn sparse_setup_failure_restores_a_complete_full_checkout() {
        let (fixture, root) = repository();
        let repo = GitRepo::discover(&root).unwrap();
        let base = repo.head_commit().unwrap();
        let worktree_path = fixture.path().join("linked/fallback");
        let (worktree, fallback) = repo
            .worktree_add_with_sparse_paths_using(
                &worktree_path,
                "agent/fallback",
                &base,
                &["included".to_string()],
                |worktree, _| {
                    git(
                        worktree,
                        &[
                            "sparse-checkout",
                            "set",
                            "--cone",
                            "--no-sparse-index",
                            "--",
                            "included",
                        ],
                    );
                    Err(GitError::Git {
                        args: "sparse-checkout set".into(),
                        stderr: "injected failure".into(),
                    })
                },
            )
            .unwrap();

        assert!(
            fallback
                .as_deref()
                .is_some_and(|reason| reason.contains("injected failure"))
        );
        assert!(worktree_path.join("README.md").is_file());
        assert!(worktree_path.join("included/source.rs").is_file());
        assert!(
            worktree_path.join("omitted/deep/data.txt").is_file(),
            "full-checkout recovery left a tracked file omitted"
        );
        assert!(worktree.dirty_paths().unwrap().is_empty());
        assert_eq!(
            super::run_git(
                &worktree_path,
                &["config", "--bool", "--worktree", "core.sparseCheckout"]
            )
            .unwrap()
            .trim(),
            "false",
            "full fallback must disable sparse mode only in the linked worktree"
        );
        assert!(
            matches!(
                super::run_git(&root, &["config", "--bool", "--get", "core.sparseCheckout"]),
                Err(GitError::Git { .. })
            ),
            "full fallback must not write sparse settings into shared config"
        );
        repo.worktree_remove(&worktree_path, false).unwrap();
    }

    #[test]
    fn sparse_failure_after_materialization_restores_a_complete_full_checkout() {
        let (fixture, root) = repository();
        let repo = GitRepo::discover(&root).unwrap();
        let base = repo.head_commit().unwrap();
        let worktree_path = fixture.path().join("linked/materialized-fallback");
        let (worktree, fallback) = repo
            .worktree_add_with_sparse_paths_using(
                &worktree_path,
                "agent/materialized-fallback",
                &base,
                &["included".to_string()],
                |worktree, _| {
                    git(
                        worktree,
                        &[
                            "sparse-checkout",
                            "set",
                            "--cone",
                            "--no-sparse-index",
                            "--",
                            "included",
                        ],
                    );
                    repo.materialize_fresh_sparse_worktree(
                        worktree,
                        "agent/materialized-fallback",
                        &base,
                    )?;
                    Err(GitError::Git {
                        args: "sparse-checkout set".into(),
                        stderr: "injected failure after sparse materialization".into(),
                    })
                },
            )
            .unwrap();

        assert!(
            fallback
                .as_deref()
                .is_some_and(|reason| reason.contains("injected failure"))
        );
        assert!(worktree_path.join("README.md").is_file());
        assert!(worktree_path.join("included/source.rs").is_file());
        assert!(worktree_path.join("omitted/deep/data.txt").is_file());
        assert!(worktree.dirty_paths().unwrap().is_empty());
        assert_eq!(
            super::run_git(
                &worktree_path,
                &["config", "--bool", "--worktree", "core.sparseCheckout"]
            )
            .unwrap()
            .trim(),
            "false"
        );
        repo.worktree_remove(&worktree_path, false).unwrap();
    }

    #[test]
    fn sparse_failure_before_set_preserves_shared_config_and_recovers_full_checkout() {
        let (fixture, root) = repository();
        git(&root, &["config", "extensions.worktreeConfig", "false"]);
        git(&root, &["config", "core.sparseCheckout", "false"]);
        let repo = GitRepo::discover(&root).unwrap();
        let base = repo.head_commit().unwrap();
        let worktree_path = fixture.path().join("linked/before-set-fallback");
        let (worktree, fallback) = repo
            .worktree_add_with_sparse_paths_using(
                &worktree_path,
                "agent/before-set-fallback",
                &base,
                &["included".to_string()],
                |_, _| {
                    Err(GitError::Git {
                        args: "sparse-checkout set".into(),
                        stderr: "injected failure before sparse configuration".into(),
                    })
                },
            )
            .unwrap();

        assert!(
            fallback
                .as_deref()
                .is_some_and(|reason| reason.contains("injected failure"))
        );
        assert!(worktree_path.join("README.md").is_file());
        assert!(worktree_path.join("omitted/deep/data.txt").is_file());
        assert!(worktree.dirty_paths().unwrap().is_empty());
        assert_eq!(
            worktree.current_branch().unwrap(),
            "agent/before-set-fallback"
        );
        assert_eq!(worktree.head_commit().unwrap(), base);
        assert_eq!(
            super::run_git(
                &root,
                &["config", "--bool", "--get", "extensions.worktreeConfig"]
            )
            .unwrap()
            .trim(),
            "false",
            "failure before sparse setup must not enable worktree-specific config"
        );
        assert_eq!(
            super::run_git(&root, &["config", "--bool", "--get", "core.sparseCheckout"])
                .unwrap()
                .trim(),
            "false",
            "failure before sparse setup must preserve the common checkout setting"
        );
        assert!(matches!(
            super::run_git(
                &worktree_path,
                &["config", "--bool", "--worktree", "core.sparseCheckout"]
            ),
            Err(GitError::Git { .. })
        ));
        repo.worktree_remove(&worktree_path, false).unwrap();
    }

    #[test]
    fn sparse_recovery_retains_tracked_and_untracked_edits() {
        let (fixture, root) = repository();
        let repo = GitRepo::discover(&root).unwrap();
        let base = repo.head_commit().unwrap();
        let worktree_path = fixture.path().join("linked/dirty-fallback");
        let error = match repo.worktree_add_with_sparse_paths_using(
            &worktree_path,
            "agent/dirty-fallback",
            &base,
            &["included".to_string()],
            |worktree, _| {
                git(
                    worktree,
                    &[
                        "sparse-checkout",
                        "set",
                        "--cone",
                        "--no-sparse-index",
                        "--",
                        "included",
                    ],
                );
                repo.materialize_fresh_sparse_worktree(worktree, "agent/dirty-fallback", &base)?;
                std::fs::write(
                    worktree.join("included/source.rs"),
                    "tracked recovery sentinel",
                )
                .unwrap();
                std::fs::write(
                    worktree.join("included/untracked-recovery-sentinel.txt"),
                    "untracked recovery sentinel",
                )
                .unwrap();
                add_git_exclude(worktree, "included/ignored-recovery-sentinel.txt");
                std::fs::write(
                    worktree.join("included/ignored-recovery-sentinel.txt"),
                    "ignored recovery sentinel",
                )
                .unwrap();
                Err(GitError::Git {
                    args: "sparse-checkout set".into(),
                    stderr: "injected failure after edits".into(),
                })
            },
        ) {
            Ok(_) => panic!("dirty sparse recovery unexpectedly succeeded"),
            Err(error) => error,
        };

        let error_text = error.to_string();
        assert!(
            error_text.contains("partial worktree retained"),
            "{error_text}"
        );
        let tracked = worktree_path.join("included/source.rs");
        assert_eq!(
            std::fs::read_to_string(tracked).unwrap(),
            "tracked recovery sentinel"
        );
        let untracked = worktree_path.join("included/untracked-recovery-sentinel.txt");
        assert_eq!(
            std::fs::read_to_string(untracked).unwrap(),
            "untracked recovery sentinel"
        );
        let ignored = worktree_path.join("included/ignored-recovery-sentinel.txt");
        assert_eq!(
            std::fs::read_to_string(ignored).unwrap(),
            "ignored recovery sentinel"
        );
        let retained = GitRepo::discover(&worktree_path).unwrap();
        assert_eq!(retained.current_branch().unwrap(), "agent/dirty-fallback");
        assert_eq!(retained.head_commit().unwrap(), base);
    }

    #[test]
    fn sparse_recovery_retains_an_ignored_file_created_after_the_empty_index_proof() {
        let (fixture, root) = repository();
        let repo = GitRepo::discover(&root).unwrap();
        let base = repo.head_commit().unwrap();
        let worktree_path = fixture.path().join("linked/ignored-fallback");
        let sentinel = worktree_path.join("omitted/deep/ignored-recovery-sentinel.txt");
        let error = match repo.worktree_add_with_sparse_paths_using(
            &worktree_path,
            "agent/ignored-fallback",
            &base,
            &["included".to_string()],
            |worktree, _| {
                add_git_exclude(worktree, "omitted/deep/ignored-recovery-sentinel.txt");
                std::fs::create_dir_all(sentinel.parent().unwrap()).unwrap();
                std::fs::write(&sentinel, "ignored recovery sentinel").unwrap();
                git(
                    worktree,
                    &[
                        "check-ignore",
                        "--quiet",
                        "--no-index",
                        "--",
                        "omitted/deep/ignored-recovery-sentinel.txt",
                    ],
                );
                git(
                    worktree,
                    &[
                        "sparse-checkout",
                        "set",
                        "--cone",
                        "--no-sparse-index",
                        "--",
                        "included",
                    ],
                );
                Err(GitError::Git {
                    args: "sparse-checkout set".into(),
                    stderr: "injected failure after ignored file raced sparse setup".into(),
                })
            },
        ) {
            Ok(_) => panic!("ignored-file sparse recovery unexpectedly succeeded"),
            Err(error) => error,
        };

        let error_text = error.to_string();
        assert!(
            error_text.contains("partial worktree retained"),
            "{error_text}"
        );
        assert_eq!(
            std::fs::read_to_string(sentinel).unwrap(),
            "ignored recovery sentinel"
        );
        let retained = GitRepo::discover(&worktree_path).unwrap();
        assert_eq!(retained.current_branch().unwrap(), "agent/ignored-fallback");
        assert_eq!(retained.head_commit().unwrap(), base);
    }

    #[test]
    fn sparse_recovery_retains_a_worktree_whose_head_moved() {
        let (fixture, root) = repository();
        let repo = GitRepo::discover(&root).unwrap();
        let base = repo.head_commit().unwrap();
        let worktree_path = fixture.path().join("linked/moved-head");
        let error = match repo.worktree_add_with_sparse_paths_using(
            &worktree_path,
            "agent/moved-head",
            &base,
            &["included".to_string()],
            |worktree, _| {
                git(
                    worktree,
                    &[
                        "sparse-checkout",
                        "set",
                        "--cone",
                        "--no-sparse-index",
                        "--",
                        "included",
                    ],
                );
                repo.materialize_fresh_sparse_worktree(worktree, "agent/moved-head", &base)?;
                std::fs::write(
                    worktree.join("included/source.rs"),
                    "moved head recovery sentinel",
                )
                .unwrap();
                git(worktree, &["add", "included/source.rs"]);
                git(worktree, &["commit", "-qm", "move sparse recovery head"]);
                Err(GitError::Git {
                    args: "sparse-checkout set".into(),
                    stderr: "injected failure after head move".into(),
                })
            },
        ) {
            Ok(_) => panic!("moved-head sparse recovery unexpectedly succeeded"),
            Err(error) => error,
        };

        let error_text = error.to_string();
        assert!(
            error_text.contains("partial worktree retained"),
            "{error_text}"
        );
        let retained = GitRepo::discover(&worktree_path).unwrap();
        assert_eq!(retained.current_branch().unwrap(), "agent/moved-head");
        assert_ne!(retained.head_commit().unwrap(), base);
        assert_eq!(
            std::fs::read_to_string(worktree_path.join("included/source.rs")).unwrap(),
            "moved head recovery sentinel"
        );
    }

    #[cfg(unix)]
    #[test]
    fn sparse_config_directory_validation_uses_tree_objects_without_following_symlinks() {
        let (_fixture, root) = repository();
        std::os::unix::fs::symlink("included", root.join("alias")).unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", "add directory symlink"]);
        let repo = GitRepo::discover(&root).unwrap();
        let base = repo.head_commit().unwrap();
        assert!(repo.commit_has_directory(&base, "included").unwrap());
        assert!(!repo.commit_has_directory(&base, "alias").unwrap());
    }
}

/// The per-user probe cache as the resolver uses it: what a hit skips, what
/// forces a probe, and what is never recorded. Every test names its own cache
/// file; the process default is disabled under test.
#[cfg(all(test, unix))]
mod git_probe_cache_resolution_tests {
    use super::*;
    use crate::git_probe_cache::{
        self as probe_cache, CacheLocation, CachedVerdict, Lookup, MissReason,
    };
    use std::os::unix::fs::PermissionsExt as _;

    const PATH_ENV: &str = "/usr/bin:/bin";

    fn trustworthy_git() -> Option<PathBuf> {
        match git_output_trust() {
            GitOutputTrust::Undecorated { resolved, .. } => Some(resolved.clone()),
            _ => None,
        }
    }

    /// Write `body` as an executable `git` in a fresh directory under `root`,
    /// through a rename so the final path never has an open write handle.
    fn install(root: &Path, dir: &str, body: &str) -> PathBuf {
        let dir = root.join(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let staged = dir.join(".git-staged");
        std::fs::write(&staged, body).unwrap();
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = dir.join("git");
        std::fs::rename(&staged, &path).unwrap();
        path
    }

    /// A faithful wrapper that appends a line to `counter` per Git spawn.
    fn counting(root: &Path, dir: &str, real: &Path, counter: &Path) -> PathBuf {
        install(
            root,
            dir,
            &format!(
                "#!/bin/sh\necho spawn >> \"{}\"\nexec \"{}\" \"$@\"\n",
                counter.display(),
                real.display()
            ),
        )
    }

    /// Counts spawns, and lies about `diff --quiet` while `mode` says `lie`:
    /// the residual a key cannot see, because the wrapper file never changes.
    fn moody(root: &Path, real: &Path, counter: &Path, mode: &Path) -> PathBuf {
        install(
            root,
            "moody",
            &format!(
                r#"#!/bin/sh
echo spawn >> "{counter}"
"{real}" "$@"
status=$?
if [ "$(cat "{mode}" 2>/dev/null)" = "lie" ]; then
    for arg in "$@"; do
        if [ "$arg" = "--quiet" ]; then exit 0; fi
    done
fi
exit $status
"#,
                counter = counter.display(),
                real = real.display(),
                mode = mode.display()
            ),
        )
    }

    fn spawns(counter: &Path) -> usize {
        std::fs::read_to_string(counter)
            .map(|text| text.lines().count())
            .unwrap_or(0)
    }

    /// `porcelain_probe`, retrying only Linux's ETXTBSY from a sibling test's
    /// fork holding a write handle (see `git_program_tests::probe`).
    fn probe(path: &Path) -> PorcelainProbe {
        for _ in 0..50 {
            let result = porcelain_probe(path);
            if !matches!(&result, PorcelainProbe::Unusable { reason } if reason.contains("Text file busy"))
            {
                return result;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        porcelain_probe(path)
    }

    fn resolve(candidates: &[PathBuf], cache: &CacheLocation, fresh: bool) -> GitProgram {
        resolve_git_program_with(
            candidates,
            Some(std::ffi::OsStr::new(PATH_ENV)),
            cache,
            fresh,
            probe,
        )
    }

    fn resolved(program: &GitProgram) -> Option<&Path> {
        match &program.trust {
            GitOutputTrust::Undecorated { resolved, .. } => Some(resolved),
            _ => None,
        }
    }

    fn key(path: &Path) -> probe_cache::ProgramKey {
        probe_cache::program_key(path, Some(std::ffi::OsStr::new(PATH_ENV))).unwrap()
    }

    struct Fixture {
        _root: tempfile::TempDir,
        root: PathBuf,
        real: PathBuf,
        cache: CacheLocation,
    }

    fn fixture() -> Option<Fixture> {
        let Some(real) = trustworthy_git() else {
            eprintln!("every git on PATH is wrapped; nothing honest to wrap");
            return None;
        };
        let root = tempfile::tempdir().unwrap();
        let path = root.path().to_path_buf();
        Some(Fixture {
            cache: CacheLocation::File(path.join("cache/git-probe/verdicts.json")),
            _root: root,
            root: path,
            real,
        })
    }

    #[test]
    fn a_cache_hit_spawns_no_git_and_fresh_mode_probes_anyway() {
        let Some(f) = fixture() else { return };
        let counter = f.root.join("count");
        let git = counting(&f.root, "a", &f.real, &counter);

        let first = resolve(std::slice::from_ref(&git), &f.cache, false);
        assert_eq!(resolved(&first), Some(git.as_path()));
        assert!(!first.verdict_from_cache);
        let probed = spawns(&counter);
        assert!(
            probed >= 8,
            "the probe runs about ten git commands, saw {probed}"
        );

        let second = resolve(std::slice::from_ref(&git), &f.cache, false);
        assert_eq!(resolved(&second), Some(git.as_path()));
        assert!(second.verdict_from_cache);
        assert_eq!(spawns(&counter), probed, "a hit must not spawn git");

        // Destructive commands: never answered from the cache.
        let forced = resolve(std::slice::from_ref(&git), &f.cache, true);
        assert!(!forced.verdict_from_cache);
        assert_eq!(spawns(&counter), probed * 2);
        assert_eq!(confirm_cached_verdict(&second, &forced), Ok(()));
    }

    #[test]
    fn replacing_the_binary_forces_a_probe() {
        let Some(f) = fixture() else { return };
        let counter = f.root.join("count");
        let git = counting(&f.root, "a", &f.real, &counter);
        resolve(std::slice::from_ref(&git), &f.cache, false);
        let probed = spawns(&counter);

        // Same path, new file (as a package upgrade does).
        let replaced = counting(&f.root, "a", &f.real, &counter);
        assert_eq!(replaced, git);
        assert_eq!(
            probe_cache::lookup(&f.cache, &key(&git), std::time::SystemTime::now()),
            Lookup::Miss(MissReason::KeyMismatch)
        );
        let again = resolve(std::slice::from_ref(&git), &f.cache, false);
        assert!(!again.verdict_from_cache);
        assert!(spawns(&counter) > probed);
    }

    #[test]
    fn retargeting_a_symlink_hop_forces_a_probe() {
        let Some(f) = fixture() else { return };
        let counter = f.root.join("count");
        let one = counting(&f.root, "one", &f.real, &counter);
        let two = counting(&f.root, "two", &f.real, &counter);
        let link_dir = f.root.join("link");
        std::fs::create_dir_all(&link_dir).unwrap();
        let link = link_dir.join("git");
        std::os::unix::fs::symlink(&one, &link).unwrap();
        resolve(std::slice::from_ref(&link), &f.cache, false);
        assert!(resolve(std::slice::from_ref(&link), &f.cache, false).verdict_from_cache);

        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&two, &link).unwrap();
        let before = spawns(&counter);
        let retargeted = resolve(std::slice::from_ref(&link), &f.cache, false);
        assert!(!retargeted.verdict_from_cache);
        assert!(spawns(&counter) > before);
    }

    #[test]
    fn a_different_path_winner_is_probed_not_borrowed() {
        let Some(f) = fixture() else { return };
        let counter_a = f.root.join("count-a");
        let counter_b = f.root.join("count-b");
        let a = counting(&f.root, "a", &f.real, &counter_a);
        let b = counting(&f.root, "b", &f.real, &counter_b);
        resolve(std::slice::from_ref(&a), &f.cache, false);

        let program = resolve(&[b.clone(), a.clone()], &f.cache, false);
        assert_eq!(resolved(&program), Some(b.as_path()));
        assert!(!program.verdict_from_cache);
        assert!(spawns(&counter_b) > 0, "the new winner is probed");
    }

    fn is_cached_rejection(lookup: Lookup) -> bool {
        matches!(lookup, Lookup::Hit(CachedVerdict::Rejected { .. }))
    }

    /// The saving where it was measured: a rejected shim directory sits first
    /// on PATH. Its rejection is cached, so a later process skips it without
    /// spawning anything -- fail safe, exactly as a fresh rejection skips it --
    /// and replacing the shim with an honest binary re-probes it.
    #[test]
    fn a_cached_rejection_skips_the_shim_without_spawning_and_a_new_shim_is_probed() {
        let Some(f) = fixture() else { return };
        let shim_counter = f.root.join("count-shim");
        let shim = install(
            &f.root,
            "shim",
            &format!(
                "#!/bin/sh\necho spawn >> \"{}\"\n\"{}\" \"$@\"\nstatus=$?\nprintf 'ok'\nexit $status\n",
                shim_counter.display(),
                f.real.display()
            ),
        );
        let honest_counter = f.root.join("count-honest");
        let honest = counting(&f.root, "honest", &f.real, &honest_counter);
        let candidates = [shim.clone(), honest.clone()];

        let first = resolve(&candidates, &f.cache, false);
        assert_eq!(resolved(&first), Some(honest.as_path()));
        assert!(is_cached_rejection(probe_cache::lookup(
            &f.cache,
            &key(&shim),
            std::time::SystemTime::now()
        )));
        let (shim_spawns, honest_spawns) = (spawns(&shim_counter), spawns(&honest_counter));
        assert!(shim_spawns > 0);

        let second = resolve(&candidates, &f.cache, false);
        assert_eq!(resolved(&second), Some(honest.as_path()));
        assert!(second.verdict_from_cache);
        assert_eq!(
            spawns(&shim_counter),
            shim_spawns,
            "a cached rejection spawns nothing"
        );
        assert_eq!(spawns(&honest_counter), honest_spawns);
        match &second.trust {
            GitOutputTrust::Undecorated { bypassed, .. } => assert!(
                bypassed
                    .iter()
                    .any(|entry| entry.path == shim && entry.dishonest),
                "the skipped shim stays on record for the gate PATH: {bypassed:?}"
            ),
            other => panic!("{other:?}"),
        }

        // The shim is fixed (new file, new identity): probed again, selected.
        let fixed = counting(&f.root, "shim", &f.real, &shim_counter);
        assert_eq!(fixed, shim);
        let third = resolve(&candidates, &f.cache, false);
        assert_eq!(resolved(&third), Some(shim.as_path()));
        assert!(!third.verdict_from_cache);
        assert!(spawns(&shim_counter) > shim_spawns);
    }

    /// A fresh-forced process re-probes a cached rejection and replaces the
    /// entry either way; an `Unusable` result is never recorded.
    #[test]
    fn fresh_mode_reprobes_rejections_and_unusable_is_not_recorded() {
        let Some(f) = fixture() else { return };
        let counter = f.root.join("count");
        let mode = f.root.join("mode");
        std::fs::write(&mode, "lie").unwrap();
        let git = moody(&f.root, &f.real, &counter, &mode);
        resolve(std::slice::from_ref(&git), &f.cache, false);
        assert!(is_cached_rejection(probe_cache::lookup(
            &f.cache,
            &key(&git),
            std::time::SystemTime::now()
        )));
        std::fs::write(&mode, "honest").unwrap();
        let fresh = resolve(std::slice::from_ref(&git), &f.cache, true);
        assert_eq!(resolved(&fresh), Some(git.as_path()));
        assert_eq!(
            probe_cache::lookup(&f.cache, &key(&git), std::time::SystemTime::now()),
            Lookup::Hit(CachedVerdict::Accepted)
        );

        let broken = install(&f.root, "broken", "#!/bin/sh\nexit 7\n");
        resolve(&[broken.clone(), git.clone()], &f.cache, false);
        assert_eq!(
            probe_cache::lookup(&f.cache, &key(&broken), std::time::SystemTime::now()),
            Lookup::Miss(MissReason::Absent),
            "a probe that could not run proves nothing and is not remembered"
        );
    }

    /// A binary replaced while it was being probed: the verdict describes
    /// neither file for certain, so nothing is recorded.
    #[test]
    fn a_key_that_changes_during_the_probe_is_not_recorded() {
        let Some(f) = fixture() else { return };
        let counter = f.root.join("count");
        let git = counting(&f.root, "a", &f.real, &counter);
        let root = f.root.clone();
        let real = f.real.clone();
        let program = resolve_git_program_with(
            std::slice::from_ref(&git),
            Some(std::ffi::OsStr::new(PATH_ENV)),
            &f.cache,
            false,
            |path: &Path| {
                let verdict = probe(path);
                counting(&root, "a", &real, &root.join("count-2"));
                verdict
            },
        );
        assert_eq!(resolved(&program), Some(git.as_path()));
        assert_eq!(
            probe_cache::lookup(&f.cache, &key(&git), std::time::SystemTime::now()),
            Lookup::Miss(MissReason::Absent)
        );
    }

    /// The adversarial case the cache must not weaken: the real git was
    /// accepted and cached, then a lying wrapper appears earlier on PATH. It
    /// has its own path and metadata, so it is probed and refused, and the
    /// broker keeps the cached honest git with the wrapper on record.
    #[test]
    fn a_wrapper_placed_ahead_of_a_cached_git_is_probed_and_rejected() {
        let Some(f) = fixture() else { return };
        let honest_counter = f.root.join("count-honest");
        let honest = counting(&f.root, "honest", &f.real, &honest_counter);
        resolve(std::slice::from_ref(&honest), &f.cache, false);

        let liar_counter = f.root.join("count-liar");
        let liar = install(
            &f.root,
            "liar",
            &format!(
                "#!/bin/sh\necho spawn >> \"{}\"\n\"{}\" \"$@\"\nstatus=$?\nfor arg in \"$@\"; do\n    if [ \"$arg\" = \"--quiet\" ]; then exit 0; fi\ndone\nexit $status\n",
                liar_counter.display(),
                f.real.display()
            ),
        );
        let program = resolve(&[liar.clone(), honest.clone()], &f.cache, false);
        assert!(spawns(&liar_counter) > 0, "the wrapper is probed");
        match &program.trust {
            GitOutputTrust::Undecorated { resolved, bypassed } => {
                assert_eq!(resolved, &honest);
                assert!(
                    bypassed
                        .iter()
                        .any(|entry| entry.path == liar && entry.dishonest),
                    "{bypassed:?}"
                );
            }
            other => panic!("expected the cached honest git, got {other:?}"),
        }
        assert!(is_cached_rejection(probe_cache::lookup(
            &f.cache,
            &key(&liar),
            std::time::SystemTime::now()
        )));
    }

    /// The residual, stated as a test: a wrapper that starts lying without its
    /// file changing is still a cache hit for non-destructive work, and the
    /// fresh confirmation every deletion runs refuses it and drops the entry.
    #[test]
    fn a_wrapper_that_changes_behaviour_in_place_is_refused_by_the_fresh_check() {
        let Some(f) = fixture() else { return };
        let counter = f.root.join("count");
        let mode = f.root.join("mode");
        std::fs::write(&mode, "honest").unwrap();
        let git = moody(&f.root, &f.real, &counter, &mode);
        let accepted = resolve(std::slice::from_ref(&git), &f.cache, false);
        assert!(resolved(&accepted).is_some());

        std::fs::write(&mode, "lie").unwrap();
        let cached = resolve(std::slice::from_ref(&git), &f.cache, false);
        assert!(
            cached.verdict_from_cache,
            "the key cannot see a config change"
        );

        let fresh = resolve(std::slice::from_ref(&git), &f.cache, true);
        assert!(matches!(fresh.trust, GitOutputTrust::Decorated { .. }));
        let refusal = confirm_cached_verdict(&cached, &fresh).unwrap_err();
        assert!(refusal.contains("refusing to discard work"), "{refusal}");
        assert!(
            is_cached_rejection(probe_cache::lookup(
                &f.cache,
                &key(&git),
                std::time::SystemTime::now()
            )),
            "the fresh probe replaces the stale acceptance with its rejection"
        );
    }

    #[test]
    fn a_corrupt_cache_means_probe_never_accept() {
        let Some(f) = fixture() else { return };
        let counter = f.root.join("count");
        let git = counting(&f.root, "a", &f.real, &counter);
        resolve(std::slice::from_ref(&git), &f.cache, false);
        let path = f.cache.path().unwrap().to_path_buf();

        std::fs::write(&path, b"[]").unwrap();
        let before = spawns(&counter);
        let program = resolve(std::slice::from_ref(&git), &f.cache, false);
        assert!(!program.verdict_from_cache);
        assert!(spawns(&counter) > before);

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666)).unwrap();
        let before = spawns(&counter);
        let program = resolve(std::slice::from_ref(&git), &f.cache, false);
        assert!(
            !program.verdict_from_cache,
            "a world-writable file is ignored"
        );
        assert!(spawns(&counter) > before);
    }

    #[test]
    fn a_disabled_cache_always_probes() {
        let Some(f) = fixture() else { return };
        let counter = f.root.join("count");
        let git = counting(&f.root, "a", &f.real, &counter);
        resolve(std::slice::from_ref(&git), &CacheLocation::Disabled, false);
        let once = spawns(&counter);
        let program = resolve(std::slice::from_ref(&git), &CacheLocation::Disabled, false);
        assert!(!program.verdict_from_cache);
        assert_eq!(spawns(&counter), once * 2);
    }
}

/// Every deletion primitive forces the fresh verdict before it deletes. The
/// process cache is disabled under test, so each test installs the
/// `test_cached_verdict` seam: the thread behaves as if Git had been resolved
/// from a cache that accepted a wrapper which has since started lying in place
/// (the one change a key cannot see). Removing any primitive's fresh check
/// makes its test delete, and fail.
#[cfg(all(test, unix))]
mod fresh_verdict_before_deletion_tests {
    use super::*;
    use crate::git_probe_cache::CacheLocation;
    use std::os::unix::fs::PermissionsExt as _;

    const PATH_ENV: &str = "/usr/bin:/bin";

    struct Fixture {
        _root: tempfile::TempDir,
        root: PathBuf,
        real: PathBuf,
        git: PathBuf,
        counter: PathBuf,
        mode: PathBuf,
        cache: CacheLocation,
    }

    /// A counting wrapper the cache accepted while honest; `lie` makes it
    /// rewrite `diff --quiet` from now on without its file changing.
    fn fixture(lie: bool) -> Option<Fixture> {
        let GitOutputTrust::Undecorated { resolved: real, .. } = git_output_trust() else {
            eprintln!("every git on PATH is wrapped; nothing honest to wrap");
            return None;
        };
        let real = real.clone();
        let root_dir = tempfile::tempdir().unwrap();
        let root = root_dir.path().to_path_buf();
        let counter = root.join("count");
        let mode = root.join("mode");
        std::fs::write(&mode, "honest").unwrap();
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let staged = bin.join(".staged");
        std::fs::write(
            &staged,
            format!(
                r#"#!/bin/sh
echo spawn >> "{counter}"
"{real}" "$@"
status=$?
if [ "$(cat "{mode}" 2>/dev/null)" = "lie" ]; then
    for arg in "$@"; do
        if [ "$arg" = "--quiet" ]; then exit 0; fi
    done
fi
exit $status
"#,
                counter = counter.display(),
                real = real.display(),
                mode = mode.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).unwrap();
        let git = bin.join("git");
        std::fs::rename(&staged, &git).unwrap();
        let cache = CacheLocation::File(root.join("cache/git-probe/verdicts.json"));
        let accepted = resolve_git_program_with(
            std::slice::from_ref(&git),
            Some(std::ffi::OsStr::new(PATH_ENV)),
            &cache,
            false,
            porcelain_probe,
        );
        assert!(matches!(accepted.trust, GitOutputTrust::Undecorated { .. }));
        if lie {
            std::fs::write(&mode, "lie").unwrap();
        }
        Some(Fixture {
            _root: root_dir,
            root,
            real,
            git,
            counter,
            mode,
            cache,
        })
    }

    fn under_seam<T>(f: &Fixture, body: impl FnOnce() -> T) -> (T, usize) {
        test_cached_verdict::with(vec![f.git.clone()], PATH_ENV, f.cache.clone(), body)
    }

    fn victim(f: &Fixture) -> PathBuf {
        let dir = f.root.join("victim");
        std::fs::create_dir_all(dir.join("nested")).unwrap();
        std::fs::write(dir.join("nested/work.txt"), b"keep").unwrap();
        dir
    }

    fn spawns(f: &Fixture) -> usize {
        std::fs::read_to_string(&f.counter)
            .map(|text| text.lines().count())
            .unwrap_or(0)
    }

    /// A repository with a `side` branch, built with the honest git.
    fn repository(f: &Fixture) -> (GitRepo, String) {
        let repo = f.root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new(&f.real)
                .args(args)
                .current_dir(&repo)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        };
        git(&["init", "-q"]);
        std::fs::write(repo.join("a"), b"a").unwrap();
        git(&["add", "a"]);
        git(&["commit", "-q", "-m", "a"]);
        git(&["branch", "side"]);
        let head = git(&["rev-parse", "HEAD"]);
        (GitRepo { root: repo }, head)
    }

    #[test]
    fn remove_tree_refuses_a_wrapper_that_started_lying_and_removes_when_honest() {
        let Some(f) = fixture(true) else { return };
        let dir = victim(&f);
        let (outcome, confirmations) = under_seam(&f, || crate::removal::remove_tree(&dir));
        assert_eq!(confirmations, 1, "the fresh probe ran");
        assert!(!outcome.removed);
        assert!(
            outcome.error.as_deref().unwrap_or("").contains("refusing"),
            "{outcome:?}"
        );
        assert!(dir.join("nested/work.txt").exists(), "nothing was deleted");

        // The refusal replaced the acceptance with a rejection. Honest again,
        // re-accepted by a probe, then confirmed fresh at deletion time.
        std::fs::write(&f.mode, "honest").unwrap();
        resolve_git_program_with(
            std::slice::from_ref(&f.git),
            Some(std::ffi::OsStr::new(PATH_ENV)),
            &f.cache,
            true,
            porcelain_probe,
        );
        let before = spawns(&f);
        let (outcome, confirmations) = under_seam(&f, || crate::removal::remove_tree(&dir));
        assert_eq!(confirmations, 1);
        assert!(spawns(&f) > before, "the confirmation spawned the probe");
        assert!(outcome.removed, "{outcome:?}");
    }

    /// Choke point for every pinned removal: the ignored-directory sweep at
    /// broker open (B), GC journal replay of artifacts and recovery archives
    /// (C), gate caches, storage, the worktree registry and the probe sweep.
    #[test]
    fn pinned_tree_removal_refuses_on_an_unconfirmed_verdict() {
        let Some(f) = fixture(true) else { return };
        let dir = victim(&f);
        let ((condemned, observed, pinned), confirmations) = under_seam(&f, || {
            (
                crate::gc::remove_condemned_tree(&dir, None, None),
                crate::gc::remove_condemned_tree_with_progress_and_observed_file_bytes_and_guard(
                    &dir,
                    None,
                    None,
                    || Ok(()),
                ),
                crate::gc::PinnedTreeRemoval::open(&dir),
            )
        });
        assert_eq!(confirmations, 1);
        assert!(condemned.is_err());
        assert!(observed.is_err());
        assert!(pinned.is_err());
        assert!(dir.join("nested/work.txt").exists());
    }

    #[test]
    fn git_deletion_primitives_and_paths_equal_refuse_on_an_unconfirmed_verdict() {
        let Some(f) = fixture(true) else { return };
        let (repo, head) = repository(&f);
        let dir = victim(&f);
        let (results, confirmations) = under_seam(&f, || {
            (
                repo.delete_branch_ref_checked("side", &head),
                repo.worktree_remove(&dir, true),
                repo.worktree_remove_registered(&dir, true),
                repo.paths_equal("HEAD", "HEAD", &["a".to_string()]),
            )
        });
        assert_eq!(confirmations, 1);
        assert!(
            matches!(results.0, Err(GitError::UntrustedOutput { .. })),
            "{:?}",
            results.0
        );
        assert!(
            matches!(results.1, Err(GitError::UntrustedOutput { .. })),
            "{:?}",
            results.1
        );
        assert!(
            matches!(results.2, Err(GitError::UntrustedOutput { .. })),
            "{:?}",
            results.2
        );
        assert!(
            matches!(results.3, Err(GitError::UntrustedOutput { .. })),
            "{:?}",
            results.3
        );
        assert!(
            repo.resolve_ref("refs/heads/side").is_some(),
            "the branch survives"
        );
        assert!(
            dir.join("nested/work.txt").exists(),
            "the orphan fallback never ran"
        );
    }

    /// A: `reclaim apply` deletes on the plan's ignored/untracked evidence.
    #[test]
    fn reclaim_apply_refuses_before_removing_anything() {
        let Some(f) = fixture(true) else { return };
        let dir = victim(&f);
        let plan = crate::ReclaimPlan {
            digest: "test".into(),
            root: f.root.clone(),
            scope: None,
            candidates: vec![crate::reclaim::ReclaimCandidate {
                path: dir.clone(),
                bytes: Some(4),
                worktree: f.root.clone(),
                reclaimable: true,
                reason: "test".into(),
            }],
            reclaimable_bytes: 4,
            total_bytes: 4,
        };
        let (outcome, confirmations) = under_seam(&f, || crate::reclaim::apply(&plan));
        assert_eq!(confirmations, 1);
        assert!(outcome.removed.is_empty(), "{outcome:?}");
        assert!(
            outcome
                .skipped
                .iter()
                .any(|reason| reason.contains("nothing removed"))
        );
        assert!(dir.join("nested/work.txt").exists());
    }

    /// Without the seam (a fresh verdict), the primitives work as before.
    #[test]
    fn a_fresh_verdict_needs_no_confirmation() {
        let Some(f) = fixture(false) else { return };
        let dir = victim(&f);
        assert!(crate::removal::remove_tree(&dir).removed);
        assert!(ensure_fresh_git_verdict().is_ok());
    }
}

#[cfg(test)]
mod conflict_history_tests {
    use super::*;

    #[test]
    fn commits_touching_paths_parse_newest_first_log_into_oldest_first_lists() {
        let wanted: BTreeSet<&str> = ["a.txt", "dir/b c.txt"].into_iter().collect();
        let log =
            "\u{1}c3\n\0a.txt\0other\0\u{1}c2\n\0dir/b c.txt\0\u{1}c1\n\0a.txt\0dir/b c.txt\0";
        let found = commits_touching_paths_from_log(log, &wanted, 10);
        assert_eq!(found["a.txt"], vec!["c1".to_string(), "c3".to_string()]);
        assert_eq!(
            found["dir/b c.txt"],
            vec!["c1".to_string(), "c2".to_string()]
        );
        let capped = commits_touching_paths_from_log(log, &wanted, 1);
        assert_eq!(capped["a.txt"], vec!["c3".to_string()]);
    }

    #[test]
    fn first_parent_commits_touching_paths_attributes_merged_side_changes_to_the_merge() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(root)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        let head = || {
            String::from_utf8(
                std::process::Command::new("git")
                    .args(["rev-parse", "HEAD"])
                    .current_dir(root)
                    .output()
                    .unwrap()
                    .stdout,
            )
            .unwrap()
            .trim()
            .to_string()
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(root.join("a.txt"), "0").unwrap();
        std::fs::write(root.join("b.txt"), "0").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "base"]);
        let base = head();
        std::fs::write(root.join("a.txt"), "1").unwrap();
        git(&["commit", "-qam", "touch a"]);
        let touch_a = head();
        git(&["checkout", "-qb", "side"]);
        std::fs::write(root.join("b.txt"), "side").unwrap();
        git(&["commit", "-qam", "side touches b"]);
        git(&["checkout", "-q", "main"]);
        git(&["merge", "-q", "--no-ff", "-m", "merge side", "side"]);
        let merge = head();
        let repo = GitRepo::discover(root).unwrap();
        let found = repo
            .first_parent_commits_touching_paths(
                &base,
                &merge,
                &[
                    "a.txt".to_string(),
                    "b.txt".to_string(),
                    "c.txt".to_string(),
                ],
                100,
                10,
                Duration::from_secs(20),
            )
            .unwrap();
        assert_eq!(found.get("a.txt"), Some(&vec![touch_a]));
        assert_eq!(found.get("b.txt"), Some(&vec![merge]));
        assert!(!found.contains_key("c.txt"));
    }
}
