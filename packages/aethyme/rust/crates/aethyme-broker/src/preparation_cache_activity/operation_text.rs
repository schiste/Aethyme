//! Names and descriptions of the cache operations.

use super::*;

impl PreparationCacheOperation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WaitingForCache => "waiting_for_cache",
            Self::RotationRecovery => "rotation_recovery",
            Self::BudgetInventory => "budget_inventory",
            Self::RotationDrain => "rotation_drain",
            Self::PreparationStep => "preparation_step",
        }
    }

    pub(super) fn describe(self) -> &'static str {
        match self {
            Self::WaitingForCache => "waiting for the shared cache",
            Self::RotationRecovery => "finishing an interrupted shared-cache rotation",
            Self::BudgetInventory => "measuring the shared cache against its budget",
            Self::RotationDrain => "removing the rotated shared cache",
            Self::PreparationStep => "running preparation step",
        }
    }

    pub(super) fn items(self) -> &'static str {
        match self {
            Self::RotationRecovery | Self::RotationDrain => "entries unlinked",
            Self::BudgetInventory => "entries measured",
            Self::WaitingForCache | Self::PreparationStep => "items",
        }
    }

    pub(super) fn hint(self) -> &'static str {
        match self {
            Self::RotationRecovery | Self::RotationDrain => {
                "interrupting is safe: unlinked entries stay removed and the next prepare resumes"
            }
            Self::BudgetInventory => {
                "interrupting only skips this budget check; nothing has been removed"
            }
            Self::WaitingForCache | Self::PreparationStep => "",
        }
    }
}
