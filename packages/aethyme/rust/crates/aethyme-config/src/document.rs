//! A parsed document and its located errors.

use super::*;

impl ConfigDocument {
    /// The top-level table. Parsing guarantees the top level is a table.
    #[must_use]
    pub fn table(&self) -> &toml::Table {
        self.value
            .as_table()
            .expect("configuration documents are always tables")
    }

    /// The source location of `key_path`, when known.
    #[must_use]
    pub fn location(&self, key_path: &str) -> Option<Location> {
        self.spans.get(key_path)
    }

    /// An error located at `key_path`, reported as
    /// `file:line:col (key.path): message`.
    #[must_use]
    pub fn error_at(&self, key_path: &str, message: impl Into<String>) -> ConfigSourceError {
        ConfigSourceError::Invalid {
            path: self.path.clone(),
            location: self.location(key_path),
            key_path: (!key_path.is_empty()).then(|| key_path.to_string()),
            code: "config_invalid",
            message: message.into(),
        }
    }

    /// The document rendered as TOML text (for consumers that still take
    /// text). Comments and formatting are not preserved.
    pub fn to_toml_string(&self) -> Result<String, ConfigSourceError> {
        // Fail closed: a value TOML cannot represent is refused, never
        // rendered as an empty (policy-free) document.
        toml::to_string(&self.value).map_err(|error| ConfigSourceError::Invalid {
            path: self.path.clone(),
            location: None,
            key_path: None,
            code: "config_unrepresentable",
            message: format!("the configuration cannot be represented as TOML: {error}"),
        })
    }
}
