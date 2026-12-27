//! Continuation tokens of paged queries.

use super::*;

impl Cursor {
    /// Refuse a cursor minted for another view or another query.
    pub fn check(&self, current_view: &str, query_digest: &str) -> Result<u64, AnalysisError> {
        if self.view == current_view && self.query_digest == query_digest {
            Ok(self.offset)
        } else {
            Err(AnalysisError::StaleCursor)
        }
    }
}
