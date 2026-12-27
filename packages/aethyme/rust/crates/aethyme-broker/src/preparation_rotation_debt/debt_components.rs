//! The file names of a debt record and its witness.

use super::*;

impl RotationDebt {
    pub(super) fn record_component(repository: &str) -> io::Result<CString> {
        if !is_hex(repository, 64, 64) {
            return Err(invalid_record("repository identity is malformed"));
        }
        component(&format!("{RECORD_PREFIX}{repository}.json"))
    }

    pub(super) fn scratch_component(repository: &str) -> io::Result<CString> {
        if !is_hex(repository, 64, 64) {
            return Err(invalid_record("repository identity is malformed"));
        }
        component(&format!("{RECORD_PREFIX}{repository}{SCRATCH_SUFFIX}"))
    }

    pub(super) fn tree_witness_component(&self) -> io::Result<CString> {
        component(&format!(
            "{RECORD_PREFIX}{}-{}.witness",
            self.repository, self.transaction
        ))
    }

    pub(super) fn tree_witness_scratch_component(&self) -> io::Result<CString> {
        component(&format!(
            "{RECORD_PREFIX}{}-{}.witness{SCRATCH_SUFFIX}",
            self.repository, self.transaction
        ))
    }
}
