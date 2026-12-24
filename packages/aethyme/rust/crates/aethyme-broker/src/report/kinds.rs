//! Names of report kinds.

use super::*;

impl ReportKind {
    pub fn parse(value: &str) -> Result<Self, ReportCaptureError> {
        match value {
            "bug" => Ok(Self::Bug),
            "improvement" => Ok(Self::Improvement),
            other => Err(ReportCaptureError::InvalidKind(other.to_string())),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bug => "bug",
            Self::Improvement => "improvement",
        }
    }
}
