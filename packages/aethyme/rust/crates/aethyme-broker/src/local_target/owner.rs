//! What a controller owner may do.

use super::*;

impl ControllerOwner {
    pub fn authority_epoch(&self) -> &crate::local_authority::Epoch {
        &self.epoch
    }

    pub(crate) fn target(&self) -> &str {
        &self.target
    }

    pub(crate) fn issuer(&self) -> &str {
        &self.issuer
    }
}

pub(crate) fn authorize(
    store: &CollaborationStore,
    owner: &ControllerOwner,
) -> Result<crate::local_authority::Guard, TargetError> {
    validate_owner_project(store, owner)?;
    let guard = crate::local_authority::guard(store, &owner.epoch)?;
    validate_owner_issuer(store, owner)?;
    Ok(guard)
}
