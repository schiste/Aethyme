//! The file names of a fresh stage and its intent.

use super::*;

impl RotationDebt {
    pub(super) fn fresh_stage_component(repository: &str) -> io::Result<CString> {
        if !is_hex(repository, 64, 64) {
            return Err(invalid_record("repository identity is malformed"));
        }
        component(&format!("{FRESH_STAGE_PREFIX}{repository}"))
    }

    pub(super) fn fresh_stage_intent_component(repository: &str) -> io::Result<CString> {
        if !is_hex(repository, 64, 64) {
            return Err(invalid_record("repository identity is malformed"));
        }
        component(&format!("{FRESH_STAGE_PREFIX}{repository}.intent"))
    }

    pub(super) fn fresh_stage_intent_scratch_component(repository: &str) -> io::Result<CString> {
        if !is_hex(repository, 64, 64) {
            return Err(invalid_record("repository identity is malformed"));
        }
        component(&format!("{FRESH_STAGE_PREFIX}{repository}.intent.scratch"))
    }
}
