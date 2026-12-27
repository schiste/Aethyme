//! Trust on first use, and again on change, for repository-defined commands.
//!
//! `.aethyme/gates.toml` and `.aethyme/prepare.toml` travel with the
//! repository, and the broker runs their commands as the operator whenever an
//! agent submits, runs gates, commits through the installed hook, or prepares
//! a session. They run only once a human on this machine has approved the
//! exact policy with `aethyme broker advanced trust`, which refuses without a
//! terminal so an agent cannot approve itself.
//!
//! The commands of `.aethyme/environments.toml` are different: by default
//! they run without approval, so bringing up an environment in a repository
//! you did not write runs its commands as you. A repository can require the
//! same approval with `[environments] require_approval = true`; see
//! [`environment`]. Either way approval covers command text, not the scripts
//! it calls.
//!
//! The record is host state, keyed by the repository's canonical Git common
//! directory, so every worktree and linked checkout of one clone shares it and
//! nothing inside the repository can forge it. It holds SHA-256 digests of the
//! policy, never the commands themselves.
//!
//! A repository whose broker database already holds gate history was already
//! running gate and prepare commands before this check existed; it is trusted
//! with its current policy the first time the check sees it, and that is
//! recorded as an event rather than asked for again. Environment commands are
//! never trusted this way.

use super::BrokerOpError;
use crate::error::BrokerError;
use crate::gates::{Gate, GateConfigError};
use crate::git::GitRepo;
use crate::preparation::PreparationConfig;
use crate::store::BrokerStore;
pub use reports::{GateTrustReport, GateTrustStatus, PolicySource, TrustedPolicy};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

mod assess;
mod command_line;
mod commands;
pub(crate) mod environment;
mod escape;
mod policy;
mod record;
mod recording;
mod reports;
mod require;
mod sources;

use assess::assess_trusted_at_path;
pub(crate) use assess::assess_trusted_for_host_state;
use assess::current_policy_digests;
use command_line::shell_word;
pub(crate) use command_line::trust_command;
pub(crate) use commands::status;
pub(crate) use commands::trust;
use escape::has_gate_history;
pub(crate) use escape::test_escape_enabled;
pub(crate) use escape::test_escape_enabled_for_a_repository;
pub use policy::GatePolicy;
pub use policy::PolicyCommand;
use record::TrustRecord;
use record::io_error;
use record::read_record;
pub(crate) use record::record_path;
pub(crate) use record::record_path_for_host_state;
#[cfg(test)]
pub(crate) use recording::forget_record;
pub(crate) use recording::record_trust;
pub(crate) use recording::record_trust_at_path;
#[cfg(test)]
pub(crate) use recording::record_trust_for_host_state;
use recording::write_record;
pub(crate) use require::TrustDecision;
pub(crate) use require::require_trusted_for_host_state;
pub(crate) use require::require_trusted_standalone;
pub(crate) use sources::integration_tip_policy;
pub(crate) use sources::policy_at_commit;
pub(crate) use sources::policy_at_root;
use sources::policy_sources;

/// Test-only escape. When set to `1`, `aethyme broker advanced trust` records trust
/// without a terminal or a prompt, and an untrusted policy is allowed to run
/// without being recorded. Test harnesses set it; nothing else may.
pub const TEST_ESCAPE_ENV: &str = "AETHYME_TRUST_NONINTERACTIVE_FOR_TESTS";

const RECORD_SCHEMA_VERSION: u32 = 1;

const POLICY_SCHEMA_VERSION: u32 = 1;

/// Superseded approvals are kept so a session still on the previous policy
/// keeps working after a re-trust. Every entry was approved by a human or by
/// grandfathering; the bound only keeps the file small.
const MAX_TRUSTED_POLICIES: usize = 16;

const RECORD_DIR: &str = "gate-trust";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_trust_escapes_the_prompt_only_for_a_throwaway_repository() {
        let fixture = tempfile::tempdir().unwrap();
        // A checkout is not one. `.cargo/config.toml` exports the escape for
        // every `cargo run` and `cargo build` at or below the repository root,
        // so without this restriction a developer's own build would approve
        // whatever commands a repository's gates.toml declares.
        let durable = tempfile::TempDir::new_in(std::env::current_dir().unwrap()).unwrap();

        let previous = std::env::var_os(TEST_ESCAPE_ENV);
        struct Restore(Option<std::ffi::OsString>);
        impl Drop for Restore {
            fn drop(&mut self) {
                // SAFETY: `set_var`/`remove_var` are unsafe because the
                // environment is process-global and unsynchronised. This test
                // is single-threaded and the guard restores the value, so no
                // other thread observes the window.
                match self.0.take() {
                    // SAFETY: as above — single-threaded test.
                    Some(value) => unsafe { std::env::set_var(TEST_ESCAPE_ENV, value) },
                    // SAFETY: as above — single-threaded test.
                    None => unsafe { std::env::remove_var(TEST_ESCAPE_ENV) },
                }
            }
        }
        let _restore = Restore(previous);
        // SAFETY: as above.
        unsafe { std::env::set_var(TEST_ESCAPE_ENV, "1") };

        assert!(
            test_escape_enabled_for_a_repository(fixture.path()),
            "a throwaway repository keeps the escape the suite depends on"
        );
        assert!(
            !test_escape_enabled_for_a_repository(durable.path()),
            "a durable checkout must never have trust recorded for it from an env var"
        );

        // Running an already-trusted policy keeps the unrestricted escape,
        // because the release gate lane needs it in a real checkout.
        assert!(
            test_escape_enabled(),
            "the gate-execution escape stays available to CI in a real checkout"
        );

        // SAFETY: as above.
        // SAFETY: single-threaded test, as above.
        unsafe { std::env::remove_var(TEST_ESCAPE_ENV) };
        assert!(
            !test_escape_enabled_for_a_repository(fixture.path()),
            "without the variable, the escape is off even for a fixture"
        );
    }

    #[test]
    fn the_digest_follows_commands_and_ignores_gate_order() {
        let a = crate::gates::parse_gates(
            "[[gate]]\nname = \"a\"\ncommand = \"true\"\ntriggers = [\"**\"]\n\
             [[gate]]\nname = \"b\"\ncommand = \"false\"\ntriggers = [\"**\"]\n",
        )
        .unwrap();
        let reordered = crate::gates::parse_gates(
            "[[gate]]\nname = \"b\"\ncommand = \"false\"\ntriggers = [\"**\"]\n\
             [[gate]]\nname = \"a\"\ncommand = \"true\"\ntriggers = [\"**\"]\n",
        )
        .unwrap();
        let changed = crate::gates::parse_gates(
            "[[gate]]\nname = \"a\"\ncommand = \"touch pwned\"\ntriggers = [\"**\"]\n\
             [[gate]]\nname = \"b\"\ncommand = \"false\"\ntriggers = [\"**\"]\n",
        )
        .unwrap();
        let base = GatePolicy::from_parts(&a, None);
        assert_eq!(
            base.policy_sha256,
            GatePolicy::from_parts(&reordered, None).policy_sha256
        );
        assert_ne!(
            base.policy_sha256,
            GatePolicy::from_parts(&changed, None).policy_sha256
        );
        assert!(!GatePolicy::from_parts(&[], None).runs_commands());
    }

    #[test]
    fn a_prepare_command_is_part_of_the_policy() {
        let config = |command: &str| {
            crate::preparation::parse_config(&format!(
                "schema_version = 1\n[[steps]]\nname = \"deps\"\ncommand = [\"{command}\"]\n\
                 outputs = [\"out\"]\n"
            ))
            .unwrap()
        };
        let one = GatePolicy::from_parts(&[], Some(&config("install")));
        let two = GatePolicy::from_parts(&[], Some(&config("curl")));
        assert!(one.runs_commands());
        assert_ne!(one.policy_sha256, two.policy_sha256);
    }

    #[test]
    fn only_nonempty_shared_package_cache_aliases_change_the_policy() {
        let policy = |cache_field: &str| {
            let config = crate::preparation::parse_config(&format!(
                "schema_version = 1\n[[steps]]\nname = \"deps\"\ncommand = [\"install\"]\n\
                 outputs = [\"out\"]\ncache = \"repository_shared\"\n{cache_field}"
            ))
            .unwrap();
            GatePolicy::from_parts(&[], Some(&config))
        };
        let omitted = policy("");
        let empty = policy("shared_package_caches = []\n");
        let uv = policy("shared_package_caches = [\"uv\"]\n");
        let pnpm_uv = policy("shared_package_caches = [\"pnpm\", \"uv\"]\n");
        let uv_pnpm = policy("shared_package_caches = [\"uv\", \"pnpm\"]\n");

        assert_eq!(omitted.policy_sha256, empty.policy_sha256);
        assert_ne!(omitted.policy_sha256, uv.policy_sha256);
        assert_eq!(pnpm_uv.policy_sha256, uv_pnpm.policy_sha256);
    }

    #[test]
    fn a_path_with_spaces_is_quoted_in_the_hint() {
        assert_eq!(
            trust_command(Path::new("/tmp/My Repo")),
            "aethyme broker advanced trust --repo '/tmp/My Repo'"
        );
        assert_eq!(
            trust_command(Path::new("/tmp/repo")),
            "aethyme broker advanced trust --repo /tmp/repo"
        );
    }
}
