//! Publication policy and the remote checks a first enrollment reuses.
//!
//! `aethyme deploy` publishes its verified commit without promotion (see
//! `enrollment_publication`), reusing this module's publication-policy,
//! remote verification and local-main checks. Local promotion and the
//! publication of a promoted integration prefix were removed: work lands
//! through each session's own pull request.
//!
//! The same module owns the committed `[delivery]` and `[publication]`
//! configuration tables, which `broker push` and local acceptance read.

use crate::broker::{Broker, BrokerOpError};
use crate::git::GitRepo;
use crate::operations::{CoordinatedOperationReport, UnknownOutcomeRecovery};
use std::path::Path;

mod delivery_config;
mod local_main;
mod publication_policy;

pub(crate) use local_main::assess_local_main_sync_repo;
#[cfg(test)]
use local_main::checkout_paths_collide;
pub(crate) use local_main::ls_remote_sha;
pub(crate) use publication_policy::publication_policy_at;
pub(crate) use publication_policy::ship_operation_failure;

pub const PUBLICATION_POLICY_SCHEMA_VERSION: u32 = 1;

pub const REPOSITORY_DELIVERY_POLICY_SCHEMA_VERSION: u32 = 2;

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RepositoryDeliveryConfigTable {
    /// Retired route selector (`local_main_merge` or `pull_request`) of the
    /// removed `broker ship` command. Existing configurations still parse;
    /// the value is ignored because pull requests are the only landing path.
    #[serde(default, rename = "default")]
    _retired_default: Option<toml::Value>,
    #[serde(default)]
    push_session_branches: bool,
}

/// Typed `[delivery]` configuration.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RepositoryDeliveryConfig {
    pub schema_version: u32,
    /// Durable, repository-level authorization for `broker push`: a session
    /// may publish its own `agent/*` branch, and nothing else, without a
    /// per-command `--reason`. Absent means false.
    pub push_session_branches: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum ShipPublicationMode {
    #[default]
    Direct,
    ReviewGated,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShipPublicationPolicy {
    pub schema_version: u32,
    pub mode: ShipPublicationMode,
    /// Retired: it authorized `broker advanced ship execute --break-glass`,
    /// which was deleted with the ship commands. Existing configurations still
    /// parse; the value is ignored and `broker status` reports
    /// `config.allow-break-glass-removed` so the operator can delete it.
    #[serde(rename = "allow_break_glass", skip_serializing)]
    pub retired_allow_break_glass: Option<bool>,
}

impl Default for ShipPublicationPolicy {
    fn default() -> Self {
        Self {
            schema_version: PUBLICATION_POLICY_SCHEMA_VERSION,
            mode: ShipPublicationMode::Direct,
            retired_allow_break_glass: None,
        }
    }
}

/// Whether fast-forwarding the primary checkout's default branch is safe,
/// and the local changes that decided it.
#[derive(Debug, Clone)]
pub(crate) struct LocalMainSyncAssessment {
    /// On the expected branch at the expected head, a fast-forward, with no
    /// tracked change and no untracked path the incoming commits would hit.
    pub(crate) safe: bool,
    pub(crate) tracked_dirty_paths: Vec<String>,
    pub(crate) untracked_paths: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::{
        REPOSITORY_DELIVERY_POLICY_SCHEMA_VERSION, RepositoryDeliveryConfig, ShipPublicationMode,
        ShipPublicationPolicy, checkout_paths_collide,
    };

    #[test]
    fn checkout_collision_covers_exact_and_file_directory_replacements() {
        assert!(checkout_paths_collide("feature.txt", "feature.txt"));
        assert!(checkout_paths_collide("feature/nested.txt", "feature"));
        assert!(checkout_paths_collide("feature", "feature/nested.txt"));
        assert!(!checkout_paths_collide(".codex/local.md", "src/main.rs"));
        assert!(!checkout_paths_collide("feature-old", "feature"));
    }

    #[test]
    fn delivery_config_is_strict_about_unknown_keys() {
        assert_eq!(
            RepositoryDeliveryConfig::from_config_text("schema = 1\n").unwrap(),
            None
        );
        let config = RepositoryDeliveryConfig::from_config_text("[delivery]\n")
            .unwrap()
            .expect("delivery policy");
        assert!(!config.push_session_branches);
        assert_eq!(
            config.schema_version,
            REPOSITORY_DELIVERY_POLICY_SCHEMA_VERSION
        );
        assert!(
            RepositoryDeliveryConfig::from_config_text(
                "[delivery]\npush_session_branches = true\nallow_force = true\n"
            )
            .is_err()
        );
    }

    /// The retired `default` route selector of the removed `broker ship`
    /// command must not make an existing configuration fail to load, and it
    /// must not change what the table authorizes.
    #[test]
    fn delivery_config_ignores_the_retired_route_selector() {
        for value in [
            "\"pull_request\"",
            "\"local_main_merge\"",
            "\"reset_hard\"",
            "3",
        ] {
            let config = RepositoryDeliveryConfig::from_config_text(&format!(
                "[delivery]\ndefault = {value}\npush_session_branches = true\n"
            ))
            .unwrap()
            .expect("delivery policy");
            assert!(config.push_session_branches, "default = {value}");
        }
        let config =
            RepositoryDeliveryConfig::from_config_text("[delivery]\ndefault = \"pull_request\"\n")
                .unwrap()
                .expect("delivery policy");
        assert!(!config.push_session_branches);
    }

    /// A repository can authorize session-branch pushes on its own.
    #[test]
    fn delivery_config_accepts_push_session_branches() {
        let config = RepositoryDeliveryConfig::from_config_text(
            "[delivery]\npush_session_branches = true\n",
        )
        .unwrap()
        .expect("delivery policy");
        assert!(config.push_session_branches);
        assert!(
            RepositoryDeliveryConfig::from_config_text(
                "[delivery]\npush_session_branches = \"yes\"\n"
            )
            .is_err()
        );
    }

    /// `allow_break_glass` gated the deleted `ship execute --break-glass`.
    /// An old configuration still loads, the value changes nothing, and it
    /// never reappears in serialized policy.
    #[test]
    fn publication_policy_parses_and_ignores_the_retired_break_glass_key() {
        for value in ["true", "false"] {
            let policy = ShipPublicationPolicy::from_config_text(&format!(
                "[publication]\nmode = \"review_gated\"\nallow_break_glass = {value}\n"
            ))
            .unwrap();
            assert_eq!(policy.mode, ShipPublicationMode::ReviewGated);
            assert_eq!(
                policy.retired_allow_break_glass,
                Some(value == "true"),
                "allow_break_glass = {value}"
            );
            let json = serde_json::to_value(&policy).unwrap();
            assert!(json.get("allow_break_glass").is_none(), "{json}");
            assert!(json.get("retired_allow_break_glass").is_none(), "{json}");
        }
        let policy =
            ShipPublicationPolicy::from_config_text("[publication]\nmode = \"direct\"\n").unwrap();
        assert_eq!(policy.retired_allow_break_glass, None);
    }
}
