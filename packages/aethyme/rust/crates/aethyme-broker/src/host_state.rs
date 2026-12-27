//! Shared location and permission policy for per-user, host-scoped state.
//!
//! Repository-local broker state belongs under `.aethyme/`. Coordination that
//! must span independent clones belongs here instead. Callers choose their own
//! database filename beneath this directory.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

mod directory;
mod ephemeral;
mod errors;
mod permissions;

pub(crate) use directory::default_host_state_dir;
pub(crate) use directory::host_directory_candidates;
pub(crate) use directory::repository_key;
pub(crate) use directory::resolve_host_state_dir;
pub(crate) use ephemeral::contains_test_worktrees;
#[cfg(test)]
use ephemeral::contains_test_worktrees_from;
pub(crate) use ephemeral::host_state_dir_is_explicit;
pub(crate) use ephemeral::path_is_ephemeral;
pub(crate) use errors::describe_host_state_io;
pub(crate) use errors::describe_host_state_sqlite;
pub(crate) use permissions::default_host_cache_dir;
#[cfg(unix)]
pub(crate) use permissions::protect_host_state_path;
#[cfg(not(unix))]
pub(crate) use permissions::protect_host_state_path;

/// Which setting chose the host state directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HostStateSource {
    /// `AETHYME_HOST_STATE_DIR`.
    AethymeHostStateDir,
    /// `$XDG_STATE_HOME/aethyme`.
    XdgStateHome,
    /// The platform default under `HOME`.
    PlatformDefault,
}

/// Test-only: keep a throwaway repository's worktrees away from a worktree root
/// the host set for real repositories. `.cargo/config.toml` sets it for every
/// test, so a developer's exported `AETHYME_WORKTREE_ROOT` cannot fill that root
/// with worktree trees no database will ever account for.
///
/// Honoured only for a repository under the system temporary directory, the same
/// narrowing as the gate-trust escape: `.cargo/config.toml` also reaches
/// `cargo run`, and a real checkout must keep the root its host chose.
const TEST_CONTAIN_WORKTREES_ENV: &str = "AETHYME_TEST_CONTAIN_WORKTREES";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_throwaway_repository_in_a_test_run_ignores_a_root_outside_temp() {
        let temp = std::env::temp_dir();
        let on = Some(std::ffi::OsStr::new("1"));
        let fixture = tempfile::tempdir().unwrap();
        // A real repository exists, so it canonicalizes through a symlinked temp dir.
        let throwaway = fixture.path();
        let host_root = Path::new("/aethyme-host-root");
        let real_repository = Path::new("/aethyme-real-repository");

        assert!(contains_test_worktrees_from(on, throwaway, host_root));
        assert!(
            !contains_test_worktrees_from(None, throwaway, host_root),
            "without the test setting the host's root stays strict"
        );
        assert!(
            !contains_test_worktrees_from(on, real_repository, host_root),
            "cargo run on a real checkout keeps the host's root"
        );
        assert!(
            !contains_test_worktrees_from(on, throwaway, &temp.join("chosen-by-the-test")),
            "a root under the temporary directory is one the test chose"
        );
    }

    /// A denial must say it is a denial, and must not read as a broken install
    /// (#132: the caller's wrapper turned this into "install or upgrade Aethyme").
    #[test]
    fn denied_host_state_access_names_the_cause_and_the_override() {
        for source in [
            std::io::Error::from_raw_os_error(1), // EPERM, what macOS reports
            std::io::Error::from_raw_os_error(13), // EACCES
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied"),
        ] {
            let text = describe_host_state_io(Path::new("/host/state"), &source);
            assert!(text.contains("host-scoped"), "{text}");
            assert!(text.contains("AETHYME_HOST_STATE_DIR"), "{text}");
            assert!(
                text.contains("not a missing or outdated installation"),
                "the message must rule out the wrong remediation: {text}"
            );
        }
    }

    /// Every other I/O failure stays exactly as terse as before.
    #[test]
    fn other_host_state_errors_are_not_embellished() {
        let source = std::io::Error::new(std::io::ErrorKind::NotFound, "missing");
        let text = describe_host_state_io(Path::new("/host/state"), &source);
        assert_eq!(text, "/host/state: missing");
    }

    #[test]
    fn a_sqlite_open_failure_explains_itself_and_others_do_not() {
        let denied = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error {
                code: rusqlite::ErrorCode::CannotOpen,
                extended_code: 14,
            },
            Some("unable to open database file".into()),
        );
        let text = describe_host_state_sqlite(&denied);
        assert!(text.contains("AETHYME_HOST_STATE_DIR"), "{text}");
        assert!(
            text.contains("not a missing or outdated installation"),
            "{text}"
        );
        assert!(
            text.contains("For shared work, grant this process access"),
            "{text}"
        );
        assert!(
            text.contains("same host-state directory used by the other Aethyme sessions"),
            "{text}"
        );
        assert!(
            text.contains("only for intentionally isolated work"),
            "{text}"
        );
        assert!(text.contains("private coordination domain"), "{text}");
        assert!(
            text.contains("does not share host resource leases or capacity"),
            "{text}"
        );
        assert!(
            text.contains("sessions using the shared directory"),
            "{text}"
        );

        let unrelated = rusqlite::Error::QueryReturnedNoRows;
        assert_eq!(
            describe_host_state_sqlite(&unrelated),
            unrelated.to_string(),
            "unrelated database errors must not gain sandbox advice"
        );
    }
}
