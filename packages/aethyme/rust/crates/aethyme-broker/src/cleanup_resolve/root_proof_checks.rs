//! Validating root proofs and that they are still current.

use super::*;

pub(super) fn validate_root_proof_identities(
    proofs: &[RecoveryRootProof],
    identities: &[(String, String)],
) -> Result<(), String> {
    if proofs.len() != identities.len()
        || proofs
            .iter()
            .zip(identities)
            .any(|(proof, (reference, object_id))| {
                proof.ref_name != reference.as_str()
                    || proof.object_id != object_id.as_str()
                    || !valid_git_object_id(&proof.object_id)
            })
    {
        return Err("schema v5 recovery root proof does not match its branch identities".into());
    }
    Ok(())
}

pub(super) fn validate_root_proof_delivery_availability(
    repository: &GitRepo,
    delivery_targets: &[String],
    proofs: &[RecoveryRootProof],
) -> Result<(), String> {
    for proof in proofs {
        let available =
            root_available_from_delivery(repository, &proof.object_id, delivery_targets)?;
        if available != proof.available_from_delivery {
            return Err(format!(
                "schema v5 recovery root {} has an incorrect delivery-availability proof",
                proof.ref_name
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_available_root_proofs_from_delivery(
    repository: &GitRepo,
    delivery_targets: &[String],
    proofs: &[RecoveryRootProof],
) -> Result<(), String> {
    for proof in proofs.iter().filter(|proof| proof.available_from_delivery) {
        if !root_available_from_delivery(repository, &proof.object_id, delivery_targets)? {
            return Err(format!(
                "schema v5 recovery root {} is marked available but is not held by its recorded delivery targets",
                proof.ref_name
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_delivery_prerequisites_remain_current(
    repository: &GitRepo,
    captured_targets: &[String],
    current_targets: &[String],
) -> Result<(), String> {
    for prerequisite in captured_targets {
        let mut retained = false;
        let mut error_detail = None;
        for target in delivery_targets_prefer_exact(prerequisite, current_targets) {
            match repository.is_ancestor_checked(prerequisite, target) {
                Ok(true) => {
                    retained = true;
                    break;
                }
                Ok(false) => {}
                Err(error) => error_detail = Some(error.to_string()),
            }
        }
        if !retained {
            return Err(match error_detail {
                Some(error) => format!(
                    "captured archive prerequisite {prerequisite} could not be verified against current delivery targets: {error}"
                ),
                None => format!(
                    "captured archive prerequisite {prerequisite} is no longer retained by current delivery history"
                ),
            });
        }
    }
    Ok(())
}
