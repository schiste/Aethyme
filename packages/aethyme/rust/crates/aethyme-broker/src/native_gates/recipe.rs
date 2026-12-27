//! Recipe inputs for a job.

use super::*;

pub(super) fn recipe_inputs(
    store: &CollaborationStore,
    body: &Value,
) -> Result<Vec<String>, NativeGateError> {
    body["order"]
        .as_array()
        .ok_or(NativeGateError::Mismatch)?
        .iter()
        .map(|row| {
            let lineage = archive::retained_contribution(
                store,
                &id(row["lineage"].as_str().ok_or(NativeGateError::Mismatch)?)?,
            )?
            .ok_or(NativeGateError::Mismatch)?;
            if row["base"] != lineage.base.snapshot_id.as_str()
                || row["result"] != lineage.result.snapshot_id.as_str()
            {
                return Err(NativeGateError::Mismatch);
            }
            Ok(lineage.result.commit.as_str().to_owned())
        })
        .collect()
}
