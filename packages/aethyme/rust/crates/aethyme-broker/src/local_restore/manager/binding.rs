//! Binding a receiver.

use super::*;

pub(in super::super) fn digest(s: &str) -> Result<ObjectDigest, RestoreError> {
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(invalid("digest encoding"));
    }
    let mut bytes = [0u8; 32];
    for (i, out) in bytes.iter_mut().enumerate() {
        *out =
            u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).map_err(|_| invalid("digest encoding"))?;
    }
    Ok(ObjectDigest::from_bytes(bytes))
}

pub(super) fn native_spec(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    bundle: &VerifiedBundle,
) -> Result<ImportSpec, RestoreError> {
    let _guard = target::authorize(store, owner)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    Ok(ImportSpec {
        profile: PROFILE.into(),
        bundle: bundle.digest.hex(),
        scope: bundle.header.scope.clone(),
        receiver: store.project().as_str().into(),
        target: owner.target().into(),
        epoch: owner.authority_epoch().as_str().into(),
        header: ObjectDigest::of(&canonical(&bundle.header)?).hex(),
        sources: bundle.header.sources.len(),
        records: bundle.header.records.len(),
        limitations: bundle.header.limitations.clone(),
        status: "historical_retained".into(),
    })
}

pub fn bind_receiver(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    bundle: &VerifiedBundle,
) -> Result<ReceivingBinding, RestoreError> {
    Ok(ReceivingBinding {
        spec: native_spec(store, owner, bundle)?,
    })
}
