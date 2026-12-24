//! Typed repository policy for authoritative committed graph fragments.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod parse;

pub const GRAPH_CONFIG_RELPATH: &str = ".aethyme/config.toml";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphAuthority {
    #[default]
    Disabled,
    CommittedFragments,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct GraphIntegrityPolicy {
    pub authority: GraphAuthority,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
}

impl GraphIntegrityPolicy {
    pub fn load(repo_root: &Path) -> Result<Self, GraphIntegrityPolicyError> {
        // `.aethyme/config.toml`, `.yaml` or `.yml` (#1223), as TOML text.
        match aethyme_config::read_config_toml(
            &repo_root.join(aethyme_config::CONFIG_DIR),
            "config",
        ) {
            Ok(Some((path, text))) => Self::parse_at(&text, path),
            Ok(None) => Ok(Self::default()),
            Err(error) => Err(GraphIntegrityPolicyError::Read {
                path: error
                    .path()
                    .map_or_else(|| repo_root.join(GRAPH_CONFIG_RELPATH), Path::to_path_buf),
                message: error.to_string(),
            }),
        }
    }

    pub fn enforces_committed_fragments(&self) -> bool {
        self.authority == GraphAuthority::CommittedFragments
    }

    /// Stable cache/provenance identity for policy plus implementation.
    pub fn digest(&self) -> String {
        let authority = match self.authority {
            GraphAuthority::Disabled => "disabled",
            GraphAuthority::CommittedFragments => "committed_fragments",
        };
        let repository = self.repository.as_deref().unwrap_or("");
        format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "graph-integrity-v1\nauthority={authority}\nrepository={repository}\nengine={}\n",
                    env!("CARGO_PKG_VERSION")
                )
                .as_bytes()
            )
        )
    }
}

#[derive(Debug, thiserror::Error)]
pub enum GraphIntegrityPolicyError {
    #[error("cannot read graph integrity policy at {path}: {message}")]
    Read { path: PathBuf, message: String },
    #[error("cannot parse graph integrity policy at {path}: {message}")]
    Parse { path: PathBuf, message: String },
    #[error("invalid graph integrity policy at {path}: {message}")]
    Invalid { path: PathBuf, message: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_equivalent_toml_formatting() {
        for source in [
            "[graph]\nauthority='committed_fragments'\nrepository='owner/repo'\n",
            "[graph]\nauthority  =  \"committed_fragments\"\nrepository = \"owner/repo\"\n",
        ] {
            let policy = GraphIntegrityPolicy::parse(source).unwrap();
            assert!(policy.enforces_committed_fragments());
            assert_eq!(policy.repository.as_deref(), Some("owner/repo"));
        }
    }

    #[test]
    fn missing_policy_defaults_to_disabled() {
        let repo = tempfile::tempdir().unwrap();
        assert_eq!(
            GraphIntegrityPolicy::load(repo.path()).unwrap(),
            GraphIntegrityPolicy::default()
        );
    }
}
