//! Risks a path name alone implies.

use super::{RiskArea, RiskFlag, RiskLevel};

/// Flag a file by its *path shape* alone. Verbatim port of the
/// engine's `passes/overlays.rs::path_risks` — the predicate set, the
/// levels, and the reason strings are byte-for-byte identical so the
/// historical path-risk fixtures continue to hold.
pub(super) fn path_risks(path: &str) -> Vec<RiskFlag> {
    let lower = path.to_ascii_lowercase();
    let mut risks = Vec::new();
    if lower.contains("auth") {
        risks.push(RiskFlag::new(
            path,
            RiskArea::Auth,
            RiskLevel::High,
            "authentication boundary",
        ));
    }
    if lower.contains("permission") || lower.contains("rbac") {
        risks.push(RiskFlag::new(
            path,
            RiskArea::Permissions,
            RiskLevel::High,
            "permission boundary",
        ));
    }
    if lower.contains("secret") || lower.contains("token") || lower.contains("credential") {
        risks.push(RiskFlag::new(
            path,
            RiskArea::Secrets,
            RiskLevel::High,
            "sensitive credential surface",
        ));
    }
    if lower.contains("migration") {
        risks.push(RiskFlag::new(
            path,
            RiskArea::Migrations,
            RiskLevel::High,
            "schema change area",
        ));
    }
    if lower.contains("deploy") || lower.contains("infra") || lower.contains("terraform") {
        let level = if lower.contains("helper") || lower.contains("util") {
            RiskLevel::Low
        } else {
            RiskLevel::Medium
        };
        risks.push(RiskFlag::new(
            path,
            RiskArea::Infra,
            level,
            "infrastructure surface",
        ));
    }
    if lower.contains("billing") || lower.contains("invoice") {
        risks.push(RiskFlag::new(
            path,
            RiskArea::Billing,
            RiskLevel::Medium,
            "billing logic",
        ));
    }
    risks
}
