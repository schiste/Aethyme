//! The test escape, and whether a repository has gate history.

use super::*;

/// Whether the test-only escape is set.
///
/// The escape is read here and in [`test_escape_enabled_for_a_repository`],
/// and the two are deliberately different. Two call sites depend on it and
/// they are not the same question:
///
/// - **Running this repository's own gates** (`require_trusted`). A fresh CI
///   runner has no trust record and no gate history, so
///   `.github/workflows/aethyme-gates.yml:60-65` sets the escape to run the
///   gates this repository defines on its own `main` branch. That is a real
///   checkout, not a temp fixture, so this predicate cannot require an
///   ephemeral path — doing so would break the release gate.
/// - **Recording new trust** (`broker advanced trust`). Nothing in CI calls
///   this; it exists for a human approving a policy, and the escape
///   substitutes for the interactive prompt. That is a stronger act than
///   running an already-trusted policy, so
///   [`test_escape_enabled_for_a_repository`] restricts it to a throwaway
///   repository under the system temporary directory. An environment variable
///   is not authorization to approve commands for a real checkout, and
///   `.cargo/config.toml` applies `[env]` to every `cargo run` and
///   `cargo build` at or below the repository root — not only to `cargo test`.
pub(crate) fn test_escape_enabled() -> bool {
    std::env::var(TEST_ESCAPE_ENV).is_ok_and(|value| value == "1")
}

/// [`test_escape_enabled`], narrowed to a throwaway repository.
///
/// The test suite's fixtures write their own `gates.toml` and must not litter
/// host state with a trust record each, which is what
/// `tests/gate_trust_cli.rs` needs. Every such fixture is a
/// `tempfile::tempdir()`.
///
/// [`host_state::path_is_ephemeral`] is the same predicate the verification
/// slot uses to decide a repository is a fixture rather than durable state.
pub(crate) fn test_escape_enabled_for_a_repository(main_root: &Path) -> bool {
    test_escape_enabled() && crate::host_state::path_is_ephemeral(main_root)
}

/// Whether the repository's broker database shows gates already ran here.
pub(super) fn has_gate_history(store: &BrokerStore) -> bool {
    store
        .gate_execution_totals()
        .map(|totals| !totals.is_empty())
        .unwrap_or(false)
}
