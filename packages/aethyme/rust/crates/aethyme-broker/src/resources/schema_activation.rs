//! The explicit confirmation that activates the managed-storage schema.

use super::*;

/// A typed acknowledgement for the host-wide managed-storage floor change.
/// The default coordinator open deliberately never creates this capability.
#[allow(
    dead_code,
    reason = "managed-storage schema activation awaits coordinated host-wide writer quiescence"
)]
pub(crate) struct ManagedStorageSchemaActivationConfirmation {
    pub(super) database_identity: HostResourceDatabaseIdentity,
}

#[allow(
    dead_code,
    reason = "managed-storage schema activation awaits coordinated host-wide writer quiescence"
)]
impl ManagedStorageSchemaActivationConfirmation {
    pub(super) const ACKNOWLEDGEMENT: &'static str =
        "ACTIVATE_SHARED_HOST_MANAGED_STORAGE_SCHEMA_V4";

    pub(crate) fn explicitly_confirmed(
        database_path: &Path,
        acknowledgement: &str,
    ) -> Result<Self, HostResourceError> {
        if acknowledgement != Self::ACKNOWLEDGEMENT {
            return Err(HostResourceError::InvalidRequest(
                "managed-storage schema activation requires the exact host-wide confirmation"
                    .into(),
            ));
        }
        Ok(Self {
            database_identity: HostResourceDatabaseIdentity::capture(database_path)?,
        })
    }
}
