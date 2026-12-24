//! Raw configuration text before parsing.

use super::*;

impl ConfigText {
    /// Parse the text in its format.
    pub fn parse(&self) -> Result<ConfigDocument, ConfigSourceError> {
        parse_config_text(&self.path, self.format, &self.text)
    }

    /// The configuration as TOML text, for subsystems that parse text: TOML
    /// passes through byte-for-byte (so its own diagnostics keep their
    /// positions); YAML is validated against the strict subset and rendered
    /// from the same `toml::Value`, so it parses back to an identical value.
    pub fn toml_text(&self) -> Result<std::borrow::Cow<'_, str>, ConfigSourceError> {
        match self.format {
            ConfigFormat::Toml => Ok(std::borrow::Cow::Borrowed(&self.text)),
            ConfigFormat::Yaml => Ok(std::borrow::Cow::Owned(self.parse()?.to_toml_string()?)),
        }
    }

    /// Canonical bytes of the normalised value (see
    /// [`ConfigDocument::normalized_bytes`]).
    pub fn normalized_bytes(&self) -> Result<Vec<u8>, ConfigSourceError> {
        Ok(self.parse()?.normalized_bytes())
    }
}
