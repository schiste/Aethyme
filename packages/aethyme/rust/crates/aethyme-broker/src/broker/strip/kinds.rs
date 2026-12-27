//! The strippable directory kinds and their counters.

use super::*;

impl StripKind {
    pub(crate) fn for_name(name: &str) -> Option<Self> {
        match name {
            "node_modules" => Some(Self::NodeModules),
            ".pnpm-store" => Some(Self::PnpmStore),
            ".venv" => Some(Self::Venv),
            "target" => Some(Self::CargoTarget),
            _ => None,
        }
    }

    /// The phase counter of one directory of this kind found by discovery.
    pub(super) fn found_counter(self) -> &'static str {
        match self {
            Self::NodeModules => "checkout_strip_found_node_modules",
            Self::PnpmStore => "checkout_strip_found_pnpm_store",
            Self::Venv => "checkout_strip_found_venv",
            Self::CargoTarget => "checkout_strip_found_cargo_target",
        }
    }

    /// The phase counter of one directory of this kind moved to the trash.
    pub(super) fn stripped_counter(self) -> &'static str {
        match self {
            Self::NodeModules => "checkout_strip_stripped_node_modules",
            Self::PnpmStore => "checkout_strip_stripped_pnpm_store",
            Self::Venv => "checkout_strip_stripped_venv",
            Self::CargoTarget => "checkout_strip_stripped_cargo_target",
        }
    }
}
