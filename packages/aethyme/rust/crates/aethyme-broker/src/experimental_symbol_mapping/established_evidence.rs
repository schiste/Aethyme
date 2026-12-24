//! What an established mapping rests on.

use super::*;

impl EstablishedWithinBinding {
    pub fn observations(&self) -> (&RecordId, &RecordId) {
        (&self.left_observation, &self.right_observation)
    }

    pub fn origins(&self) -> (&RecordId, &RecordId) {
        (&self.left_origin, &self.right_origin)
    }
}
