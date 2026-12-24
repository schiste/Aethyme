//! Converting stored columns.

use super::{EnvironmentPhase, StoreError};
use crate::environments::compile::EnvironmentOwner;
use crate::managed_services::ManagedServicePhase;

pub(super) fn owner_columns(owner: &EnvironmentOwner) -> (&'static str, String) {
    match owner {
        EnvironmentOwner::Worktree { fingerprint } => ("worktree", fingerprint.clone()),
        EnvironmentOwner::Ref { name } => ("ref", name.clone()),
    }
}

pub(super) fn parse_phase(value: &str) -> Result<EnvironmentPhase, StoreError> {
    EnvironmentPhase::parse(value).ok_or_else(|| StoreError::Corrupt(format!("phase {value:?}")))
}

pub(super) fn parse_service_phase(value: &str) -> Result<ManagedServicePhase, StoreError> {
    use ManagedServicePhase::*;
    [
        Intent,
        AdmissionPending,
        Admitted,
        CreatePending,
        Created,
        StartPending,
        Running,
        RemovalPending,
        Removed,
        Settled,
    ]
    .into_iter()
    .find(|phase| phase.as_str() == value)
    .ok_or_else(|| StoreError::Corrupt(format!("component phase {value:?}")))
}

pub(super) fn parse_json(value: Option<String>) -> Result<Option<serde_json::Value>, StoreError> {
    value
        .map(|text| serde_json::from_str(&text))
        .transpose()
        .map_err(|error| StoreError::Corrupt(error.to_string()))
}
