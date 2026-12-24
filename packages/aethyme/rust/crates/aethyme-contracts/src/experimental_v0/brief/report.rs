//! Building and rendering brief problems.

use super::*;

impl BriefError {
    pub(super) fn at(path: &str, kind: BriefErrorKind) -> Self {
        Self {
            path: path.to_string(),
            kind,
        }
    }
}

impl From<BriefError> for BriefErrors {
    fn from(error: BriefError) -> Self {
        Self(vec![error])
    }
}

impl std::fmt::Display for BriefErrors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "the decision brief has {} problem(s):", self.0.len())?;
        for error in &self.0 {
            let path = if error.path.is_empty() {
                "brief"
            } else {
                &error.path
            };
            writeln!(f, "- {path}: {}", error.kind)?;
        }
        Ok(())
    }
}

impl std::error::Error for BriefErrors {}
