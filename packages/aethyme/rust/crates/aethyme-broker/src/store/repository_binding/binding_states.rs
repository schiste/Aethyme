//! Stored strings for binding state and root layout.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RepositoryWorktreeBindingState {
    LegacyUnbound,
    FreshUnbound,
    FreshReserved,
    Bound,
    RecoveryRequired,
}

impl RepositoryWorktreeBindingState {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::LegacyUnbound => "legacy_unbound",
            Self::FreshUnbound => "fresh_unbound",
            Self::FreshReserved => "fresh_reserved",
            Self::Bound => "bound",
            Self::RecoveryRequired => "recovery_required",
        }
    }

    pub(super) fn parse(value: &str) -> Result<Self, BrokerError> {
        match value {
            "legacy_unbound" => Ok(Self::LegacyUnbound),
            "fresh_unbound" => Ok(Self::FreshUnbound),
            "fresh_reserved" => Ok(Self::FreshReserved),
            "bound" => Ok(Self::Bound),
            "recovery_required" => Ok(Self::RecoveryRequired),
            _ => Err(invalid_binding(format!("unknown state {value:?}"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RepositoryWorktreeRootLayout {
    KeyedContainer,
    DirectRoot,
}

impl RepositoryWorktreeRootLayout {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::KeyedContainer => "keyed_container",
            Self::DirectRoot => "direct_root",
        }
    }

    pub(super) fn parse(value: &str) -> Result<Self, BrokerError> {
        match value {
            "keyed_container" => Ok(Self::KeyedContainer),
            "direct_root" => Ok(Self::DirectRoot),
            _ => Err(invalid_binding(format!("unknown root layout {value:?}"))),
        }
    }
}
