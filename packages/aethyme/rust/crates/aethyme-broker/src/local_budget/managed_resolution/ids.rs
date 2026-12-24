//! Nonces, binding ids and digests.

use super::*;

pub(super) fn reservation_nonce(
    owner: &ControllerOwner,
    key: &crate::collaboration_capture::OperationId,
) -> String {
    reservation_nonce_for(owner.target(), owner.issuer(), key)
}

pub(super) fn reservation_nonce_for(target: &str, issuer: &str, key: &OperationId) -> String {
    let digest = ObjectDigest::of(
        format!(
            "aethyme local resolution reservation nonce v1\0{}\0{}\0{}",
            target,
            issuer,
            key.as_str()
        )
        .as_bytes(),
    );
    format!("sha256:{}", digest.hex())
}

pub(super) fn binding_id(reservation: &RecordId, attempt_id: i64) -> RecordId {
    let digest = ObjectDigest::of(
        format!(
            "aethyme local managed resolution binding v1\0{}\0{attempt_id}",
            reservation.as_str()
        )
        .as_bytes(),
    );
    RecordId::parse(&format!("sha256:{}", digest.hex())).expect("SHA-256 record ID")
}

pub(super) fn validate_digest(value: &str) -> Result<(), BudgetError> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(BudgetError::Invalid("managed resolution digest".into()));
    }
    Ok(())
}
