//! The two project lanes and where each keeps its state.

use serde::Serialize;

use super::config::ProofConfig;
use super::config_lane::ProjectLaneConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectLane {
    Flight,
    Cert,
}

impl ProjectLane {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Flight => "flight",
            Self::Cert => "cert",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "flight" => Some(Self::Flight),
            "cert" => Some(Self::Cert),
            _ => None,
        }
    }

    pub fn config(self, config: &ProofConfig) -> &ProjectLaneConfig {
        match self {
            Self::Flight => &config.flight,
            Self::Cert => &config.cert,
        }
    }

    /// The lane's state directory, relative to a project workdir. The skill
    /// scaffolds flight at `.code-proof/flight` and cert at `.code-proof/cert`.
    pub fn state_dir(self) -> &'static str {
        match self {
            Self::Flight => ".code-proof/flight",
            Self::Cert => ".code-proof/cert",
        }
    }
}
