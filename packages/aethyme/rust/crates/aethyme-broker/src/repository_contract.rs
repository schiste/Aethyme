//! Repository deployment state pinned to a broker session.
//!
//! The Git adoption baseline answers "which commits does this session own?".
//! This module answers a different question: "which deployed Aethyme contract
//! did the broker accept when the session began?". Keeping the two snapshots
//! separate lets later compatibility policy continue an accepted session
//! without silently refreshing either authority boundary.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::Path;

mod digests;
mod managed_paths;

use digests::gate_definition_digest;
use digests::read_repository_schema;
pub use digests::repository_state_digest;
pub use managed_paths::detect_repository_mode;
pub use managed_paths::repository_managed_paths;

pub const CANONICAL_REPOSITORY_MARKER_PATH: &str = ".aethyme/repository.json";

pub const LOCAL_REPOSITORY_MARKER_PATH: &str = ".aethyme/local/repository.json";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryDeploymentMode {
    Canonical,
    LocalOnly,
}

#[derive(Debug, Deserialize)]
struct RepositoryMarker {
    schema_version: u32,
}

/// Immutable repository contract captured for one session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepositoryContract {
    /// Repository deployment schema accepted by the broker, when enrolled.
    pub repository_schema: Option<u32>,
    /// Digest of every deployment-managed path, including missing/type state.
    pub deployment_state_digest: String,
    /// Binary version that captured this snapshot.
    pub aethyme_version: String,
    /// Digest of `.aethyme/gates.toml`, when that contract exists.
    pub gate_definition_digest: Option<String>,
    /// True when an upgraded broker captured the best available state for a
    /// session created before repository-contract pinning existed.
    pub backfilled: bool,
}

impl RepositoryContract {
    pub fn capture(repo: &Path, backfilled: bool) -> Result<Self, String> {
        let mode = detect_repository_mode(repo);
        Ok(Self {
            repository_schema: read_repository_schema(repo, mode)?,
            deployment_state_digest: repository_state_digest(repo, mode)?,
            aethyme_version: env!("CARGO_PKG_VERSION").to_string(),
            gate_definition_digest: gate_definition_digest(repo)?,
            backfilled,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deployment_and_gate_digests_change_independently() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join(".aethyme")).unwrap();
        std::fs::write(
            tmp.path().join(CANONICAL_REPOSITORY_MARKER_PATH),
            r#"{"schema_version":1,"applied_migrations":[]}"#,
        )
        .unwrap();
        let first = RepositoryContract::capture(tmp.path(), false).unwrap();

        std::fs::write(tmp.path().join(".aethyme/gates.toml"), "[[gate]]\n").unwrap();
        let gates_changed = RepositoryContract::capture(tmp.path(), false).unwrap();
        assert_ne!(
            first.deployment_state_digest,
            gates_changed.deployment_state_digest
        );
        assert_ne!(
            first.gate_definition_digest,
            gates_changed.gate_definition_digest
        );
        assert_eq!(gates_changed.repository_schema, Some(1));
        assert!(!gates_changed.backfilled);
    }

    #[test]
    fn missing_repository_marker_is_recorded_without_guessing_a_schema() {
        let tmp = tempfile::tempdir().unwrap();
        let contract = RepositoryContract::capture(tmp.path(), true).unwrap();
        assert_eq!(contract.repository_schema, None);
        assert_eq!(contract.gate_definition_digest, None);
        assert!(contract.backfilled);
        assert_eq!(contract.deployment_state_digest.len(), 64);
    }
}
