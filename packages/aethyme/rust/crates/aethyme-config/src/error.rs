//! Stable codes and paths of configuration errors.

use super::*;

impl ConfigSourceError {
    /// Stable machine code for the error.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Ambiguous { .. } => "config_ambiguous_format",
            Self::Read { .. } => "config_read_failed",
            Self::Invalid { code, .. } => code,
        }
    }

    /// The file the error is about (the first twin for an ambiguity).
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Ambiguous { paths, .. } => paths.first().map(PathBuf::as_path),
            Self::Read { path, .. } | Self::Invalid { path, .. } => Some(path),
        }
    }
}

impl fmt::Display for ConfigSourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ambiguous { stem, paths } => {
                let names: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
                write!(
                    f,
                    "{} {} exist for the `{stem}` configuration; keep exactly one \
                     (Aethyme never silently prefers one format over another)",
                    names.join(" and "),
                    if names.len() == 2 { "both" } else { "all" }
                )
            }
            Self::Read { path, message } => write!(f, "read {}: {message}", path.display()),
            Self::Invalid {
                path,
                location,
                key_path,
                message,
                ..
            } => {
                write!(f, "{}", path.display())?;
                if let Some(location) = location {
                    write!(f, ":{}:{}", location.line, location.column)?;
                }
                if let Some(key_path) = key_path {
                    write!(f, " ({key_path})")?;
                }
                write!(f, ": {message}")
            }
        }
    }
}

impl std::error::Error for ConfigSourceError {}
