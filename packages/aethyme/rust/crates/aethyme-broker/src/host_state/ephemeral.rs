//! Explicit, ephemeral and test-contained state.

use super::*;

/// True when the host state directory was named explicitly rather than derived
/// from the platform default.
///
/// An explicit declaration is a deliberate choice about where durable state
/// lives, so it outranks the ephemeral-repository guard below.
pub(crate) fn host_state_dir_is_explicit() -> bool {
    ["AETHYME_HOST_STATE_DIR", "XDG_STATE_HOME"]
        .into_iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

/// True when `path` resolves inside the system temporary directory.
///
/// Repositories under the system temp directory are ephemeral - test fixtures
/// and scratch clones - and must never anchor worktrees in durable host state.
/// Worktree storage is host-scoped while the records that own it are
/// repository-local, so when such a repository is deleted its worktree tree is
/// left with no database that could ever account for it again.
pub(crate) fn path_is_ephemeral(path: &Path) -> bool {
    let temp = std::env::temp_dir();
    let temp = std::fs::canonicalize(&temp).unwrap_or(temp);
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    path.starts_with(&temp)
}

/// Whether a test run ignores the `AETHYME_WORKTREE_ROOT` value `root` for the
/// repository at `main_root`. A root under the temporary directory is one a test
/// chose for itself, so it stays in force, strict rules included.
pub(crate) fn contains_test_worktrees(main_root: &Path, root: &Path) -> bool {
    contains_test_worktrees_from(
        std::env::var_os(TEST_CONTAIN_WORKTREES_ENV).as_deref(),
        main_root,
        root,
    )
}

/// [`contains_test_worktrees`] with the environment value supplied, so the
/// narrowing is tested without mutating the process environment.
pub(super) fn contains_test_worktrees_from(
    value: Option<&std::ffi::OsStr>,
    main_root: &Path,
    root: &Path,
) -> bool {
    value.is_some_and(|value| value == "1")
        && path_is_ephemeral(main_root)
        // The root need not exist yet, so it may not canonicalize through the
        // symlink in macOS's temporary directory; compare the raw form as well.
        && !root.starts_with(std::env::temp_dir())
        && !path_is_ephemeral(root)
}
