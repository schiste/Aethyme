//! How much a file result matters.

use super::*;

impl FileResult {
    pub(super) fn weight(&self) -> (usize, usize, usize) {
        (
            self.still_imported_by.len() + self.still_read_by.len(),
            self.tests.len(),
            self.importers.len(),
        )
    }

    pub(super) fn has_content(&self) -> bool {
        !(self.importers.is_empty()
            && self.tests.is_empty()
            && self.docs.is_empty()
            && self.scope_wide.is_none()
            && self.still_imported_by.is_empty()
            && self.still_read_by.is_empty())
    }
}
