//! The config value node.

use serde::{Deserialize, Serialize};

use crate::common::SourceRange;
use crate::{NodeId, NodeKind};

mod accessors;

/// A single addressable config value (e.g., `database.url` in a
/// YAML/TOML file). Per-key granularity so `Configures` edges
/// connect code that reads each value.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ConfigValue {
    id: NodeId,
    enclosing_non_code_file_id: NodeId,
    /// Dotted path within the config file, e.g. "database.url".
    config_path: Box<str>,
    value_hash: Box<str>,
    source_range: SourceRange,
}

impl ConfigValue {
    pub fn new(
        repo: &str,
        file_path: &str,
        config_path: &str,
        value_hash: &str,
        source_range: SourceRange,
        enclosing_non_code_file_id: NodeId,
    ) -> Result<Self, ConfigValueConstructionError> {
        if file_path.is_empty() {
            return Err(ConfigValueConstructionError::EmptyFilePath);
        }
        if config_path.is_empty() {
            return Err(ConfigValueConstructionError::EmptyConfigPath);
        }
        if value_hash.is_empty() {
            return Err(ConfigValueConstructionError::EmptyValueHash);
        }
        let symbol = format!(
            "config#{}:{}",
            enclosing_non_code_file_id.hash_suffix(),
            config_path,
        );
        let id = NodeId::new(NodeKind::ConfigValue, repo, file_path, &symbol)
            .map_err(ConfigValueConstructionError::Id)?;
        Ok(ConfigValue {
            id,
            enclosing_non_code_file_id,
            config_path: config_path.into(),
            value_hash: value_hash.into(),
            source_range,
        })
    }

    pub fn id(&self) -> &NodeId {
        &self.id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigValueConstructionError {
    EmptyFilePath,
    EmptyConfigPath,
    EmptyValueHash,
    Id(crate::NodeIdConstructionError),
}

impl std::fmt::Display for ConfigValueConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyFilePath => f.write_str("ConfigValue: file_path must not be empty"),
            Self::EmptyConfigPath => f.write_str("ConfigValue: config_path must not be empty"),
            Self::EmptyValueHash => f.write_str("ConfigValue: value_hash must not be empty"),
            Self::Id(e) => {
                write!(f, "ConfigValue: ID construction failed: {e}")
            }
        }
    }
}

impl std::error::Error for ConfigValueConstructionError {}
