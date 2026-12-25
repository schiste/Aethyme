//! The file names of a fresh stage proof.

use super::*;

impl RotationDebt {
    pub(super) fn fresh_stage_proof_component(repository: &str) -> io::Result<CString> {
        if !is_hex(repository, 64, 64) {
            return Err(invalid_record("repository identity is malformed"));
        }
        component(&format!("{FRESH_STAGE_PREFIX}{repository}.proof"))
    }

    pub(super) fn fresh_stage_proof_scratch_component(repository: &str) -> io::Result<CString> {
        if !is_hex(repository, 64, 64) {
            return Err(invalid_record("repository identity is malformed"));
        }
        component(&format!("{FRESH_STAGE_PREFIX}{repository}.proof.scratch"))
    }
}
