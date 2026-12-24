//! The names of the phases.

use super::*;

impl Phase {
    pub(super) fn code(self) -> String {
        serde_json::to_value(self)
            .expect("enum serializes")
            .as_str()
            .expect("string enum")
            .into()
    }

    pub(super) fn parse(code: &str) -> Result<Self, TargetError> {
        serde_json::from_value(serde_json::Value::String(code.into()))
            .map_err(|_| TargetError::Corrupt(format!("unknown controller phase {code}")))
    }

    pub(super) fn working(self) -> bool {
        matches!(
            self,
            Self::Admitting
                | Self::WaveFrozen
                | Self::Composing
                | Self::Verifying
                | Self::ReadyForAcceptance
                | Self::AwaitingProviderOrReview
        )
    }

    pub(super) fn waiting(self) -> bool {
        matches!(
            self,
            Self::WaitingForInput | Self::WaitingForCapacity | Self::WaitingForBudget
        )
    }
}
