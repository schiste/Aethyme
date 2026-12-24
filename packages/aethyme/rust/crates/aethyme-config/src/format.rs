//! Configuration formats and their extensions.

use super::*;

impl ConfigFormat {
    /// The format a file extension selects, if it is a configuration one.
    #[must_use]
    pub fn from_extension(extension: &str) -> Option<Self> {
        match extension {
            "toml" => Some(Self::Toml),
            "yaml" | "yml" => Some(Self::Yaml),
            _ => None,
        }
    }

    /// The format a path's extension selects.
    #[must_use]
    pub fn from_path(path: &Path) -> Option<Self> {
        Self::from_extension(path.extension()?.to_str()?)
    }

    /// Stable lowercase name (`toml` or `yaml`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Toml => "toml",
            Self::Yaml => "yaml",
        }
    }

    /// The extension a newly written file of this format uses.
    #[must_use]
    pub fn extension(self) -> &'static str {
        self.as_str()
    }
}
