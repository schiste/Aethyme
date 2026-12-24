//! Atomic publication of a new repository-local broker database.
//!
//! Existing databases stay on the ordinary migration path. A new database is
//! built at a private sibling name with its compatibility floor and
//! `fresh_unbound` identity already committed, then published with a
//! no-replace hard link. This module does not create a worktree root or run
//! startup reconciliation; the broker lifecycle gates root-dependent writes
//! until an explicit worktree-start reservation is durably completed.
//!
//! Safe fresh-database publication and identity-bound root writes are currently
//! supported on Unix platforms, including the macOS/Linux target family. A
//! non-Unix build refuses an absent database and refuses identity-bound v54
//! rows; compatible legacy-unbound databases retain their existing migration
//! path. Equivalent safe filesystem identity and no-replace publication
//! primitives are required before enabling fresh bindings elsewhere.

#[cfg(not(unix))]
use super::repository_binding::RepositoryWorktreeBindingState;
use super::*;

mod binding_locks;
mod entry_points;
mod legacy_check;
#[cfg(unix)]
mod unix;

pub(crate) use binding_locks::acquire_repository_binding_lock;
pub(crate) use binding_locks::acquire_repository_binding_lock_for_explicit_recovery;
pub(super) use entry_points::open_existing_for_explicit_recovery;
pub(super) use entry_points::open_in_repo;
pub(super) use legacy_check::verify_legacy_database_file_for_binding;

#[cfg(unix)]
const FRESH_DATABASE_MAX_BYTES: u64 = 64 * 1024 * 1024;

#[cfg(unix)]
const FRESH_DATABASE_BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(unix)]
const FRESH_DATABASE_LOCK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(unix)]
const FRESH_DATABASE_MAX_INTEGRITY_ROWS: usize = 64;

#[cfg(all(test, not(unix)))]
mod unsupported_platform_tests {
    use super::*;

    #[test]
    fn fresh_database_refuses_without_creating_the_database_or_parent() {
        let owner = tempfile::tempdir().unwrap();
        let repo_root = owner.path().join("repository");
        std::fs::create_dir(&repo_root).unwrap();
        let database = repo_root.join(".aethyme/broker.db");

        let error = match open_in_repo(&repo_root, &database) {
            Ok(_) => panic!("non-Unix fresh database publication must refuse"),
            Err(error) => error,
        };
        assert!(matches!(
            error,
            BrokerError::InvalidRepositoryWorktreeBinding(message)
                if message.contains("safe fresh repository database publication is currently supported only on Unix")
        ));
        assert!(!database.exists());
        assert!(!repo_root.join(".aethyme").exists());
    }
}
