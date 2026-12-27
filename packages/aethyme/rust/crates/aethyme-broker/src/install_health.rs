//! Whether this machine's Aethyme installation is coherent and current.
//!
//! Four failures motivated this module, and none announced itself.
//!
//! **The pair split.** `aethyme` and `aethyme-engine-cli` are one product in
//! two binaries and must be installed together. On a machine that develops
//! Aethyme they are installed by `cargo install --path`, once per session, from
//! whichever worktree that session happens to own — so two sessions installing
//! on the same afternoon leave a router from one branch beside an engine from
//! another. Both report a plausible version. Nothing anywhere compares them.
//!
//! **The old process.** A new installation selector affects future launches,
//! not an agent or supervisor that already loaded an older CLI. Its build is
//! compared with the router selected by this process's PATH.
//!
//! **The stale release.** `aethyme update check` has always computed the right
//! answer, and nothing ever ran it.
//!
//! **The stale Claude plugin.** Claude Code caches the plugin's hook files by
//! `plugin.json` version. When the bundled hooks change without a version bump,
//! an installed copy can keep running the old behavior after the CLI updates.
//! The CLI now compares the installed files with the copies embedded at build
//! time and names the update or reinstall command when they differ.
//!
//! So the answers are reported where they are already free: `aethyme plugin
//! status`, which exists to say whether the installation works, and the
//! `SessionStart` hook, which fires at a turn boundary that costs no tokens.
//!
//! ## Reporting is the whole contract
//!
//! Nothing here installs, upgrades, or repairs anything. Plugin freshness is
//! checked from local files only, and the session hook never waits on a network.
//! `aethyme update` keeps its stance that changing binaries is explicit and
//! confirmed; this only ever prints a sentence and names the command a person
//! may choose to run.

use crate::update::{self, UpdateAction, UpdateChannel};
use crate::update_cache;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

mod claude_plugin;
mod identity;
mod install_roots;
mod pair;
mod path_search;
mod release_warning;
mod root_warnings;
mod session_start;

use claude_plugin::claude_plugin_warning_from_root;
#[cfg(test)]
use claude_plugin::installed_plugin_file_matches;
pub use identity::build_identity;
pub use identity::pair_state;
pub use identity::pair_warning;
use install_roots::display_path_bounded;
#[cfg(test)]
use install_roots::known_install_root_paths;
use install_roots::known_install_roots;
pub use pair::resolve_pair;
use pair::resolve_pair_with_router_identity;
pub(crate) use pair::version_banner;
pub(crate) use path_search::first_line_of;
pub(crate) use path_search::resolve_on_path;
pub use release_warning::cached_release_warning;
use release_warning::prime_release_cache;
use root_warnings::running_process_warning;
#[cfg(test)]
use session_start::disabled_by;
pub use session_start::session_start_warnings;
pub(crate) use session_start::session_start_warnings_with_build;

/// Set to `off` to silence every notice and suppress the cache refresh.
pub const DISABLE_ENVIRONMENT_VARIABLE: &str = "AETHYME_UPDATE_CHECK";

const CLAUDE_PLUGIN_ROOT_ENVIRONMENT_VARIABLE: &str = "CLAUDE_PLUGIN_ROOT";

const CLAUDE_PLUGIN_REPAIR_COMMAND: &str = "claude plugin marketplace update aethyme && \
    claude plugin update aethyme@aethyme";

const CLAUDE_PLUGIN_REINSTALL_COMMAND: &str = "claude plugin uninstall aethyme@aethyme && \
    claude plugin install aethyme@aethyme";

// The command-side hook logic is distributed as a Claude plugin, separately
// from this binary. Embed the files the hook runs so a newly installed CLI can
// recognize a cached plugin that still carries older hook behavior.
const CLAUDE_PLUGIN_HOOK_FILES: &[(&str, &[u8])] = &[
    (
        "hooks/hooks.json",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../plugins/aethyme/hooks/hooks.json"
        )),
    ),
    (
        "hooks/aethyme-hook.sh",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../plugins/aethyme/hooks/aethyme-hook.sh"
        )),
    ),
];

pub const ROUTER_BINARY: &str = "aethyme";

pub const ENGINE_BINARY: &str = "aethyme-engine-cli";

/// How the router and engine on this machine relate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairState {
    /// Both report the same build.
    Aligned(String),
    /// Both are installed and they disagree — the failure this module exists for.
    Split { router: String, engine: String },
    /// The router is installed and the engine is not.
    EngineMissing,
    /// At least one build could not be read, so no claim is possible.
    Unknown,
}

const MAX_KNOWN_INSTALL_ROOTS: usize = 5;

const MAX_ROOT_DISPLAY_CHARS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
struct KnownInstallRoot {
    path: PathBuf,
    selected_by_path: bool,
    has_router_entry: bool,
    has_engine_entry: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_install_root_candidates_are_fixed_and_deduplicated() {
        let home = PathBuf::from("/home/example");
        let cargo_home = home.join(".cargo");
        let cargo_install_root = PathBuf::from("/opt/aethyme-cargo-root");
        let path_router = PathBuf::from("/opt/selected-bin/aethyme");

        let roots = known_install_root_paths(
            Some(&cargo_install_root),
            Some(&cargo_home),
            Some(&home),
            Some(&path_router),
        );

        assert_eq!(
            roots,
            vec![
                PathBuf::from("/opt/aethyme-cargo-root/bin"),
                PathBuf::from("/home/example/.cargo/bin"),
                PathBuf::from("/home/example/.local/bin"),
                PathBuf::from("/opt/selected-bin"),
            ]
        );
        assert!(roots.len() <= MAX_KNOWN_INSTALL_ROOTS);
    }

    fn write_bundled_plugin_hooks(root: &std::path::Path) {
        for (relative_path, bundled) in CLAUDE_PLUGIN_HOOK_FILES {
            let path = root.join(relative_path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bundled).unwrap();
        }
    }

    #[test]
    fn plugin_hook_comparison_refuses_oversized_or_nonregular_files() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("hook");
        std::fs::write(&path, "larger than the embedded hook").unwrap();
        assert!(!installed_plugin_file_matches(&path, b"small"));
        assert!(!installed_plugin_file_matches(root.path(), b""));
        std::fs::write(&path, b"small").unwrap();
        assert!(installed_plugin_file_matches(&path, b"small"));
        std::fs::write(&path, b"other").unwrap();
        assert!(!installed_plugin_file_matches(&path, b"small"));
    }

    #[test]
    fn a_current_claude_plugin_is_silent() {
        let root = tempfile::tempdir().unwrap();
        write_bundled_plugin_hooks(root.path());

        assert_eq!(
            claude_plugin_warning_from_root(Some(root.path().as_os_str().to_os_string())),
            None
        );
    }

    #[test]
    fn a_missing_claude_plugin_root_is_silent() {
        assert_eq!(claude_plugin_warning_from_root(None), None);
    }

    #[test]
    fn stale_or_incomplete_claude_hooks_name_update_and_reinstall_commands() {
        let root = tempfile::tempdir().unwrap();
        write_bundled_plugin_hooks(root.path());
        std::fs::write(root.path().join("hooks/hooks.json"), b"stale hooks").unwrap();

        let plugin_root = Some(root.path().as_os_str().to_os_string());
        let warning =
            claude_plugin_warning_from_root(plugin_root.clone()).expect("stale plugin warning");
        assert!(warning.contains(CLAUDE_PLUGIN_REPAIR_COMMAND));
        assert!(warning.contains(CLAUDE_PLUGIN_REINSTALL_COMMAND));

        std::fs::remove_file(root.path().join("hooks/aethyme-hook.sh")).unwrap();
        let warning =
            claude_plugin_warning_from_root(plugin_root).expect("incomplete plugin warning");
        assert!(warning.contains("missing or has stale hook files"));
    }

    #[test]
    fn the_program_name_is_dropped_and_the_build_kept() {
        assert_eq!(
            build_identity("aethyme 0.7.17 (v0.7.17)"),
            Some("0.7.17 (v0.7.17)")
        );
        assert_eq!(
            build_identity("aethyme-engine-cli 0.7.17 (v0.7.17)"),
            Some("0.7.17 (v0.7.17)")
        );
    }

    #[test]
    fn build_date_is_not_part_of_the_pair_identity() {
        let router = build_identity(
            "aethyme 0.7.18 (build_revision=abcdef0123456789 build_commit=abcdef0123456789) build_date=2026-09-14T10:00:00Z",
        );
        let engine = build_identity(
            "aethyme-engine-cli 0.7.18 (build_revision=abcdef0123456789 build_commit=abcdef0123456789) build_date=2026-09-14T10:00:01Z",
        );
        assert_eq!(router, engine);
        assert_eq!(
            router,
            Some("0.7.18 (build_revision=abcdef0123456789 build_commit=abcdef0123456789)")
        );
    }

    /// A banner that is only a version is still a banner.
    #[test]
    fn a_bare_version_is_its_own_identity() {
        assert_eq!(build_identity("0.7.17"), Some("0.7.17"));
        assert_eq!(build_identity("  0.7.17  "), Some("0.7.17"));
    }

    /// A digit inside the program name must not be mistaken for the version.
    #[test]
    fn a_digit_inside_a_word_does_not_start_the_version() {
        assert_eq!(
            build_identity("aethyme2 0.7.17 (v0.7.17)"),
            Some("0.7.17 (v0.7.17)")
        );
    }

    #[test]
    fn a_banner_without_a_version_yields_nothing() {
        assert_eq!(build_identity("aethyme unknown"), None);
        assert_eq!(build_identity(""), None);
    }

    /// The exact skew observed on the maintainer's machine: one version, two
    /// commits. A check that compared only `version` would have called this
    /// aligned.
    #[test]
    fn two_builds_of_one_version_from_different_commits_are_a_split() {
        let state = pair_state(
            Some("0.7.16 (v0.7.16-8-gf74bf96b)"),
            Some("0.7.16 (v0.7.16-6-g080d3c8a)"),
        );
        assert!(matches!(state, PairState::Split { .. }), "{state:?}");
        let warning = pair_warning(&state).expect("a split pair must be reported");
        assert!(warning.contains("v0.7.16-8-gf74bf96b"), "{warning}");
        assert!(warning.contains("v0.7.16-6-g080d3c8a"), "{warning}");
        assert!(warning.contains("aethyme-cli"), "{warning}");
        assert!(warning.contains("aethyme-engine"), "{warning}");
    }

    #[test]
    fn a_matched_pair_says_nothing() {
        let state = pair_state(Some("0.7.17 (v0.7.17)"), Some("0.7.17 (v0.7.17)"));
        assert_eq!(state, PairState::Aligned("0.7.17 (v0.7.17)".into()));
        assert_eq!(pair_warning(&state), None);
    }

    #[test]
    fn a_missing_engine_is_named_rather_than_called_a_mismatch() {
        let state = pair_state(Some("0.7.17 (v0.7.17)"), None);
        assert_eq!(state, PairState::EngineMissing);
        let warning = pair_warning(&state).expect("a missing engine must be reported");
        assert!(warning.contains(ENGINE_BINARY), "{warning}");
        assert!(warning.contains("not optional"), "{warning}");
    }

    /// Nothing readable means no claim, not a guess.
    #[test]
    fn an_unreadable_pair_is_silent() {
        assert_eq!(pair_state(None, None), PairState::Unknown);
        assert_eq!(pair_state(None, Some("0.7.17")), PairState::Unknown);
        assert_eq!(pair_warning(&PairState::Unknown), None);
    }

    /// Only an explicit off value opts out. `1` reads as "on" to most people,
    /// and silently disabling on it would be the worst possible reading.
    #[test]
    fn only_an_explicit_off_value_opts_out() {
        for value in ["0", "off", "false", "no", " off "] {
            assert!(disabled_by(Some(value)), "{value:?} must opt out");
        }
        for value in ["1", "on", "true", "yes", ""] {
            assert!(!disabled_by(Some(value)), "{value:?} must not opt out");
        }
        assert!(!disabled_by(None), "unset must not opt out");
    }
}
