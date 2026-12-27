//! The impact modes.

use super::*;

impl GraphImpactMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "calls" => Some(Self::Calls),
            "imports" => Some(Self::Imports),
            "documents" => Some(Self::Documents),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Calls => "calls",
            Self::Imports => "imports",
            Self::Documents => "documents",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Calls => "Calls",
            Self::Imports => "Imports",
            Self::Documents => "Documents",
        }
    }
}
