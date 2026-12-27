//! Repository VCS capability selection and bounded Jujutsu commands.

use crate::jj_workspace_lock::{Patience, WorkspaceLock, acquire};
use retirement_wait::retirement_lock_wait;
use std::fs::{self, OpenOptions};
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

mod colocation;
mod forget_claim;
mod forget_failures;
mod jj_output;
mod jj_program;
mod jj_run;
mod metadata_check;
mod metadata_paths;
mod retirement_wait;
mod workspace_add;
mod workspace_forget;
mod workspace_names;

#[cfg(test)]
use colocation::colocation_status_is_enabled;
#[cfg(test)]
pub(crate) use forget_failures::forget_failure_counter;
pub(crate) use forget_failures::record_forget_failure;
#[cfg(test)]
use forget_failures::record_last_forget_failure;
pub(crate) use forget_failures::with_workspace_lock_within;
pub(crate) use jj_output::parse_conflicted_file_paths_json;
pub(crate) use jj_output::working_copy_changes;
pub(crate) use jj_program::jj_command;
use jj_program::jj_is_available;
#[cfg(test)]
pub(crate) use jj_program::resolve_jj_program;
pub(crate) use jj_program::run_jj_within;
pub(crate) use jj_run::run_jj;
pub(crate) use jj_run::run_jj_as_recorded;
pub(crate) use jj_run::run_jj_in_canonical_checkout;
pub(crate) use jj_run::run_jj_in_canonical_checkout_within;
use metadata_check::workspace_metadata;
pub(crate) use metadata_paths::is_generated_workspace_metadata;
#[cfg(test)]
pub(crate) use metadata_paths::is_shared_workspace_metadata;
pub(crate) use metadata_paths::is_shared_workspace_residue;
pub(crate) use metadata_paths::is_workspace_metadata_path;
use workspace_names::session_workspace_name;
pub(crate) use workspace_names::workspace_name;
pub(crate) use workspace_names::workspace_name_for;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VcsBackend {
    GitOnly,
    JjColocated,
}

/// JJ's own name for the workspace of the repository's main checkout.
const JJ_MAIN_WORKSPACE: &str = "default";

/// Keep the same workspace lock from admission through the forget command.
/// Dropping the guard after a refused move leaves JJ metadata untouched.
pub(crate) struct WorkspaceForget<'a> {
    root: &'a Path,
    name: &'a str,
    _lock: WorkspaceLock,
}

/// Where the last failed forget's message is kept: detached workers discard
/// their stderr, and the message is the only record of why JJ refused.
pub(crate) const LAST_FORGET_FAILURE_FILE: &str = ".aethyme/run/jj-workspace-forget-last-failure";

/// Bytes of a failure message kept.
const LAST_FORGET_FAILURE_MAX: usize = 4096;

/// How long a forget waits for the workspace lock before reporting it busy.
const JJ_FORGET_LOCK_WAIT: Duration = Duration::from_secs(10);

/// How long a workspace add waits behind any one holder of the workspace
/// lock. Longer than any holder runs: another add or a forget (a JJ command,
/// killed after 10 minutes) or the operation-history trim (only its abandon,
/// killed after [`crate::jj_op_history::ABANDON_LIMIT`]), so an add in a queue
/// that moves still runs, and a lock that never frees fails with a clear
/// error.
const JJ_ADD_LOCK_WAIT: Duration = Duration::from_secs(11 * 60);

/// Where `jj` is usually installed when it is not on the caller's `PATH`,
/// in order: Homebrew on Apple silicon, then Homebrew on Intel and manual
/// installs. An agent's shell or a launchd job can start the broker with a
/// `PATH` that lacks them, and every JJ step then failed with ENOENT
/// (`could not run jj ... workspace forget ...`).
const JJ_FALLBACK_PROGRAMS: &[&str] = &["/opt/homebrew/bin/jj", "/usr/local/bin/jj"];

#[derive(Clone, Copy, PartialEq)]
enum MetadataCheck {
    Complete,
    Residue,
}

#[cfg(test)]
mod tests {
    /// Each forget failure the helpers produce gets its own counter, and the
    /// last one is kept on disk (bounded) for the dry-run report.
    #[test]
    fn a_forget_failure_is_classified_and_its_message_kept() {
        let root = tempfile::tempdir().unwrap();
        let busy = acquire(root.path(), "a test", Patience::Total(Duration::ZERO)).unwrap();
        let lock_error =
            acquire(root.path(), "a test", Patience::Total(Duration::ZERO)).unwrap_err();
        drop(busy);
        assert_eq!(
            forget_failure_counter(&lock_error),
            "jj_workspace_forget_failed_lock_busy"
        );
        let missing = run_jj_within(
            &root.path().join("no-such-directory"),
            &["--version"],
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert_eq!(
            forget_failure_counter(&missing),
            "jj_workspace_forget_failed_not_run"
        );
        assert_eq!(
            forget_failure_counter("jj workspace forget -- x failed (exit status: 1): Error: boom"),
            "jj_workspace_forget_failed_jj_error"
        );
        assert_eq!(
            forget_failure_counter("jj workspace forget exceeded its 600 s command limit"),
            "jj_workspace_forget_failed_timed_out"
        );
        assert_eq!(
            forget_failure_counter("spawned JJ workspace has no agent/<slug> branch: main"),
            "jj_workspace_forget_failed_other"
        );

        record_last_forget_failure(root.path(), "session 7", &"x".repeat(10_000));
        let kept = std::fs::read_to_string(root.path().join(LAST_FORGET_FAILURE_FILE)).unwrap();
        assert!(kept.len() <= LAST_FORGET_FAILURE_MAX && kept.contains("session 7: x"));
        record_last_forget_failure(root.path(), "session 8", "jj failed");
        let kept = std::fs::read_to_string(root.path().join(LAST_FORGET_FAILURE_FILE)).unwrap();
        assert!(kept.ends_with("session 8: jj failed\n"), "{kept}");
    }

    /// A forget (run under the lifecycle lock by cleanup and retirement)
    /// must give up while a workspace add holds the lock, not queue behind it.
    #[test]
    fn a_forget_gives_up_while_a_workspace_add_holds_the_lock() {
        let root = tempfile::tempdir().unwrap();
        let _held = acquire(root.path(), "a test", Patience::Total(Duration::ZERO)).unwrap();
        let started = std::time::Instant::now();
        let error = VcsBackend::JjColocated
            .forget_workspace_within(root.path(), "gone", Duration::from_millis(200))
            .unwrap_err();
        assert!(error.contains("busy"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// An add behind a held workspace lock gives up after its bound with an
    /// error naming the lock, instead of waiting without end.
    #[test]
    fn a_workspace_add_gives_up_after_its_bound_while_the_lock_is_held() {
        let root = tempfile::tempdir().unwrap();
        let _held = acquire(root.path(), "a test", Patience::Total(Duration::ZERO)).unwrap();
        let started = std::time::Instant::now();
        let error = VcsBackend::JjColocated
            .add_workspace_within(
                root.path(),
                "new",
                &root.path().join("new"),
                "@",
                Duration::from_millis(200),
            )
            .unwrap_err();
        assert!(error.contains("jj-workspace.lock"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(JJ_ADD_LOCK_WAIT > crate::jj_op_history::ABANDON_LIMIT);
    }

    use super::*;

    #[test]
    fn backend_config_accepts_explicit_git_and_jj_and_defaults_to_auto() {
        let repository = tempfile::tempdir().unwrap();
        fs::create_dir_all(repository.path().join(".aethyme")).unwrap();
        fs::create_dir(repository.path().join(".jj")).unwrap();
        assert_eq!(
            VcsBackend::detect(repository.path()).unwrap(),
            VcsBackend::JjColocated
        );

        fs::write(
            repository.path().join(".aethyme/config.toml"),
            "[vcs]\nbackend = 'git'\n",
        )
        .unwrap();
        assert_eq!(
            VcsBackend::detect(repository.path()).unwrap(),
            VcsBackend::GitOnly
        );

        fs::write(
            repository.path().join(".aethyme/config.toml"),
            "[vcs]\nbackend = 'jj'\n",
        )
        .unwrap();
        assert_eq!(
            VcsBackend::detect(repository.path()).unwrap(),
            VcsBackend::JjColocated
        );
    }

    #[test]
    fn shared_workspace_metadata_requires_exact_layout_and_store() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("repo");
        let checkout = fixture.path().join("checkout");
        let metadata = checkout.join(".jj");
        let working_copy = metadata.join("working_copy");
        fs::create_dir_all(root.join(".jj/repo")).unwrap();
        fs::create_dir_all(&working_copy).unwrap();
        fs::write(metadata.join(".gitignore"), "/*\n").unwrap();
        fs::write(metadata.join("repo"), "../../repo/.jj/repo/").unwrap();
        fs::write(working_copy.join("type"), "local").unwrap();
        fs::write(working_copy.join("checkout"), []).unwrap();
        fs::write(working_copy.join("tree_state"), []).unwrap();
        assert!(is_shared_workspace_metadata(&root, &checkout));

        fs::write(working_copy.join("notes"), "preserve me").unwrap();
        assert!(!is_shared_workspace_metadata(&root, &checkout));
        fs::remove_file(working_copy.join("notes")).unwrap();

        let other_store = fixture.path().join("other-store");
        fs::create_dir(&other_store).unwrap();
        fs::write(metadata.join("repo"), "../../other-store").unwrap();
        assert!(!is_shared_workspace_metadata(&root, &checkout));

        fs::remove_file(metadata.join("repo")).unwrap();
        fs::create_dir(metadata.join("repo")).unwrap();
        assert!(!is_shared_workspace_metadata(&root, &checkout));
    }

    /// An interrupted removal leaves any subset of the generated entries.
    /// What JJ did not generate, or another store, is still preserved.
    #[test]
    fn workspace_residue_accepts_only_what_is_left_of_the_generated_layout() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("repo");
        let checkout = fixture.path().join("checkout");
        let metadata = checkout.join(".jj");
        fs::create_dir_all(root.join(".jj/repo")).unwrap();
        fs::create_dir_all(metadata.join("working_copy")).unwrap();
        fs::write(metadata.join("working_copy/type"), "local").unwrap();
        assert!(is_shared_workspace_residue(&root, &checkout));
        assert!(!is_shared_workspace_metadata(&root, &checkout));

        fs::write(metadata.join("notes"), "preserve me").unwrap();
        assert!(!is_shared_workspace_residue(&root, &checkout));
        fs::remove_file(metadata.join("notes")).unwrap();

        fs::create_dir(fixture.path().join("other-store")).unwrap();
        fs::write(metadata.join("repo"), "../../other-store").unwrap();
        assert!(!is_shared_workspace_residue(&root, &checkout));
        fs::write(metadata.join("repo"), "../../repo/.jj/repo").unwrap();
        assert!(is_shared_workspace_residue(&root, &checkout));
    }

    /// JJ names the main checkout's workspace `default`. A session with that
    /// slug needs another name, and must never forget the main workspace.
    #[test]
    fn a_session_named_default_never_names_the_main_workspace() {
        assert_eq!(
            session_workspace_name("agent/default").unwrap(),
            "default.session"
        );
        assert_eq!(
            workspace_name(Path::new("/worktrees/default")).as_deref(),
            Some("default.session")
        );
        assert_eq!(session_workspace_name("agent/fix-it").unwrap(), "fix-it");
    }

    #[test]
    fn structured_conflict_path_output_preserves_spaces_and_deduplicates() {
        assert_eq!(
            parse_conflicted_file_paths_json(
                r#"["src/lib.rs", "docs/user guide.md", "src/lib.rs"]"#
            )
            .unwrap(),
            ["docs/user guide.md", "src/lib.rs"]
        );
        assert!(parse_conflicted_file_paths_json("not json").is_err());
    }

    #[test]
    fn colocation_status_parser_rejects_non_colocated_and_unknown_output() {
        assert!(colocation_status_is_enabled(
            "Workspace is currently colocated with Git."
        ));
        assert!(!colocation_status_is_enabled(
            "Workspace is currently not colocated with Git."
        ));
        assert!(!colocation_status_is_enabled("unexpected JJ output"));
    }
}

#[cfg(test)]
mod jj_program_tests {
    use super::resolve_jj_program;
    use std::path::{Path, PathBuf};

    fn install(directory: &Path, mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::create_dir_all(directory).unwrap();
        let program = directory.join("jj");
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(mode)).unwrap();
        program
    }

    /// `jj` on `PATH` wins and is still spawned by name; without one the
    /// first installed fallback is used; a non-executable file is skipped;
    /// with nothing installed the name is kept so the spawn fails as before.
    #[test]
    fn jj_falls_back_to_its_usual_install_locations_only_when_not_on_path() {
        let root = tempfile::tempdir().unwrap();
        let on_path = root.path().join("path");
        let homebrew = install(&root.path().join("homebrew"), 0o755);
        let unrunnable = install(&root.path().join("unrunnable"), 0o644);
        let missing = root.path().join("missing/jj");
        let fallbacks = [
            missing.to_str().unwrap(),
            unrunnable.to_str().unwrap(),
            homebrew.to_str().unwrap(),
        ];
        let empty_path = std::env::join_paths([root.path().join("empty")]).unwrap();
        assert_eq!(
            resolve_jj_program(Some(&empty_path), &fallbacks),
            homebrew,
            "not on PATH: the installed fallback"
        );
        assert_eq!(resolve_jj_program(None, &fallbacks), homebrew);
        install(&on_path, 0o755);
        let path = std::env::join_paths([root.path().join("empty"), on_path]).unwrap();
        assert_eq!(
            resolve_jj_program(Some(&path), &fallbacks),
            PathBuf::from("jj")
        );
        assert_eq!(
            resolve_jj_program(Some(&empty_path), &fallbacks[..2]),
            PathBuf::from("jj"),
            "nothing installed: spawned by name, failing as before"
        );
    }
}
