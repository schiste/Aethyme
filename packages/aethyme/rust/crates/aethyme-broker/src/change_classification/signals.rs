//! Contract surfaces, risk signals and size tier names.

use super::*;

impl ContractSurface {
    /// Whether this can be relied on as "no contract touched".
    pub fn is_clear(&self) -> bool {
        matches!(self, Self::Clear)
    }
}

impl RiskSignals {
    /// Whether the named signal is set. An unknown contract scan counts as set:
    /// a caller relaxing something on "no contract touched" must not do so on
    /// a scan that never ran.
    pub fn is_set(&self, name: &str) -> Option<bool> {
        if !SIGNAL_NAMES.contains(&name) {
            return None;
        }
        // Not determined is not clear.
        if self.unknown.iter().any(|unknown| unknown == name) {
            return Some(true);
        }
        Some(match name {
            "sensitive_paths" => !self.sensitive_paths.is_empty(),
            "contract_surface" => !self.contract_surface.is_clear(),
            "gate_policy" => !self.gate_policy.is_empty(),
            "workflows" => !self.workflows.is_empty(),
            "migrations" => !self.migrations.is_empty(),
            "dependency_manifest" => !self.dependency_manifest.is_empty(),
            "from_fork" => self.from_fork,
            "first_time_contributor" => self.first_time_contributor,
            "authored_by_model" => self.authored_by_model,
            _ => return None,
        })
    }

    /// The names of every set signal, in [`SIGNAL_NAMES`] order.
    pub fn set_names(&self) -> Vec<&'static str> {
        SIGNAL_NAMES
            .iter()
            .copied()
            .filter(|name| self.is_set(name) == Some(true))
            .collect()
    }
}

impl SizeTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Trivial => "trivial",
            Self::Normal => "normal",
            Self::Large => "large",
        }
    }
}
