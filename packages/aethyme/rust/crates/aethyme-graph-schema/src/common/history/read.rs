//! Read access to the recorded entries.

use super::{Modification, ModificationHistory};

impl ModificationHistory {
    pub fn entries(&self) -> &[Modification] {
        &self.entries
    }

    pub fn most_recent(&self) -> Option<&Modification> {
        self.entries.first()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
