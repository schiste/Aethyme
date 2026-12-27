//! What a risk flag says. Variant order is the serialized and sort order.

use serde::{Deserialize, Serialize};

/// A coarse risk category. Producer-local mirror of the engine's
/// `model::risk::RiskArea`. Variant order is load-bearing: it feeds
/// the derived [`Ord`] that canonicalizes the overlay's bytes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RiskArea {
    Auth,
    Permissions,
    Secrets,
    Migrations,
    Infra,
    Billing,
    SharedCore,
    Destructive,
    UserDefined(String),
}

/// Severity of a flagged surface. Producer-local mirror of the
/// engine's `model::risk::RiskLevel`; variant order matters for the
/// derived [`Ord`] (Low < Medium < High).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RiskLevel {
    Low,
    Medium,
    High,
}

/// One flagged surface: a scope (a file path), its risk area and
/// level, and a human-readable reason. Field order is fixed at
/// `scope, area, level, reason` to match the engine's derived sort.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RiskFlag {
    pub scope: String,
    pub area: RiskArea,
    pub level: RiskLevel,
    pub reason: String,
}

impl RiskFlag {
    pub fn new(
        scope: impl Into<String>,
        area: RiskArea,
        level: RiskLevel,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            scope: scope.into(),
            area,
            level,
            reason: reason.into(),
        }
    }
}
