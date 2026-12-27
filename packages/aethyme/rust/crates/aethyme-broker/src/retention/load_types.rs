//! Errors and warnings of loading a policy.

use super::*;

#[derive(Debug, thiserror::Error)]
pub enum RetentionConfigError {
    #[error("cannot read broker retention config at {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("broker.toml: {0}")]
    Parse(String),
    #[error("unsupported retention policy schema {found}; this binary supports schema {supported}")]
    UnsupportedSchema { found: u32, supported: u32 },
    #[error("retention.{field}={value} is invalid: {constraint}")]
    InvalidValue {
        field: &'static str,
        value: String,
        constraint: &'static str,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct RetentionConfigWarning {
    /// The dotted configuration key that was ignored.
    pub field: String,
    pub message: String,
}

impl std::fmt::Display for RetentionConfigWarning {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.field, self.message)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RetentionPolicyLoadReport {
    pub policy: RetentionPolicy,
    pub warnings: Vec<RetentionConfigWarning>,
}
