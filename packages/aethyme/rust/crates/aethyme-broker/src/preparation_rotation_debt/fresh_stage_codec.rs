//! Encoding and decoding fresh stage records.

use super::*;

impl FreshStageProof {
    pub(super) fn encode(&self) -> io::Result<Vec<u8>> {
        let bytes = serde_json::to_vec(self).map_err(|error| {
            invalid_record(&format!("could not encode fresh-store proof: {error}"))
        })?;
        if bytes.len() as u64 > MAX_RECORD_BYTES {
            return Err(invalid_record("fresh-store proof exceeds its size limit"));
        }
        Ok(bytes)
    }
}

pub(super) fn decode_fresh_stage_intent(
    file: ReadComponent,
    debt: &RotationDebt,
) -> io::Result<FreshStageIntent> {
    let intent: FreshStageIntent = serde_json::from_slice(&file.bytes)
        .map_err(|error| invalid_record(&format!("fresh-stage intent is malformed: {error}")))?;
    intent.validate(debt)?;
    if encode_fresh_stage_intent(&intent)? != file.bytes {
        return Err(invalid_record("fresh-stage intent is not canonical"));
    }
    Ok(intent)
}

pub(super) fn decode_fresh_stage_proof(
    file: ReadComponent,
    debt: &RotationDebt,
) -> io::Result<FreshStageProof> {
    let proof: FreshStageProof = serde_json::from_slice(&file.bytes)
        .map_err(|error| invalid_record(&format!("fresh-stage proof is malformed: {error}")))?;
    proof.validate(debt)?;
    if proof.encode()? != file.bytes {
        return Err(invalid_record("fresh-stage proof is not canonical"));
    }
    Ok(proof)
}

pub(super) fn encode_fresh_stage_intent(intent: &FreshStageIntent) -> io::Result<Vec<u8>> {
    intent.validate(&intent.debt)?;
    let bytes = serde_json::to_vec(intent).map_err(|error| {
        invalid_record(&format!("could not encode fresh-stage intent: {error}"))
    })?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(invalid_record("fresh-stage intent exceeds its size limit"));
    }
    Ok(bytes)
}
