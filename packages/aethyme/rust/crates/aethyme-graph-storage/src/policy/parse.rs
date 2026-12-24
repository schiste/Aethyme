//! Reading the `[graph]` table into a typed policy.

use std::path::PathBuf;

use super::{
    GRAPH_CONFIG_RELPATH, GraphAuthority, GraphIntegrityPolicy, GraphIntegrityPolicyError,
};

impl GraphIntegrityPolicy {
    /// Parse policy bytes obtained from an exact Git tree without consulting
    /// the invoking worktree.
    pub fn parse(text: &str) -> Result<Self, GraphIntegrityPolicyError> {
        Self::parse_at(text, PathBuf::from(GRAPH_CONFIG_RELPATH))
    }

    pub(super) fn parse_at(text: &str, path: PathBuf) -> Result<Self, GraphIntegrityPolicyError> {
        let value =
            text.parse::<toml::Value>()
                .map_err(|error| GraphIntegrityPolicyError::Parse {
                    path: path.clone(),
                    message: error.to_string(),
                })?;
        let Some(graph) = value.get("graph") else {
            return Ok(Self::default());
        };
        let Some(table) = graph.as_table() else {
            return Err(GraphIntegrityPolicyError::Invalid {
                path,
                message: "[graph] must be a TOML table".into(),
            });
        };
        let Some(authority) = table.get("authority") else {
            return Ok(Self::default());
        };
        let Some(authority) = authority.as_str() else {
            return Err(GraphIntegrityPolicyError::Invalid {
                path,
                message: "graph.authority must be a string".into(),
            });
        };
        let authority = match authority {
            "disabled" => GraphAuthority::Disabled,
            "committed_fragments" => GraphAuthority::CommittedFragments,
            other => {
                return Err(GraphIntegrityPolicyError::Invalid {
                    path,
                    message: format!(
                        "unsupported graph.authority {other:?}; expected disabled or committed_fragments"
                    ),
                });
            }
        };
        let repository = table
            .get("repository")
            .map(|value| {
                value
                    .as_str()
                    .ok_or_else(|| GraphIntegrityPolicyError::Invalid {
                        path: path.clone(),
                        message: "graph.repository must be a string".into(),
                    })
                    .and_then(|value| {
                        if value.is_empty() || value.contains(':') {
                            Err(GraphIntegrityPolicyError::Invalid {
                                path: path.clone(),
                                message: "graph.repository must be non-empty and contain no ':'"
                                    .into(),
                            })
                        } else {
                            Ok(value.to_string())
                        }
                    })
            })
            .transpose()?;
        if authority == GraphAuthority::CommittedFragments && repository.is_none() {
            return Err(GraphIntegrityPolicyError::Invalid {
                path,
                message: "graph.repository is required for committed_fragments authority".into(),
            });
        }
        Ok(Self {
            authority,
            repository,
        })
    }
}
