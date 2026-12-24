//! Whether a detector applies to a repository.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetectorApplicability {
    Applicable { evidence: String },
    NotApplicable { reason: String },
}

impl DetectorApplicability {
    pub fn is_applicable(&self) -> bool {
        matches!(self, Self::Applicable { .. })
    }

    pub fn reason(&self) -> &str {
        match self {
            Self::Applicable { evidence } => evidence,
            Self::NotApplicable { reason } => reason,
        }
    }
}
