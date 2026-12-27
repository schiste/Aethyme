//! Reading fresh stage records.

use super::*;

pub(super) fn read_fresh_stage_intent(
    root: &File,
    repository: &str,
) -> io::Result<Option<FreshStageIntent>> {
    let name = RotationDebt::fresh_stage_intent_component(repository)?;
    read_component(root.as_raw_fd(), &name)?
        .map(|file| {
            let intent: FreshStageIntent =
                serde_json::from_slice(&file.bytes).map_err(|error| {
                    invalid_record(&format!("fresh-stage intent is malformed: {error}"))
                })?;
            intent.validate(&intent.debt)?;
            if encode_fresh_stage_intent(&intent)? != file.bytes {
                return Err(invalid_record("fresh-stage intent is not canonical"));
            }
            Ok(intent)
        })
        .transpose()
}

pub(super) fn read_fresh_stage_proof(
    root: &File,
    repository: &str,
) -> io::Result<Option<FreshStageProof>> {
    let name = RotationDebt::fresh_stage_proof_component(repository)?;
    read_component(root.as_raw_fd(), &name)?
        .map(|file| {
            let proof: FreshStageProof = serde_json::from_slice(&file.bytes).map_err(|error| {
                invalid_record(&format!("fresh-stage proof is malformed: {error}"))
            })?;
            proof.validate(&proof.debt)?;
            if proof.encode()? != file.bytes {
                return Err(invalid_record("fresh-stage proof is not canonical"));
            }
            Ok(proof)
        })
        .transpose()
}
