//! Key paths to source locations.

use super::key_path::strip_indices;
use super::*;

impl ConfigSpans {
    pub(crate) fn insert(&mut self, key_path: String, location: Location) {
        self.locations.entry(key_path).or_insert(location);
    }

    /// The location of `key_path`. A path without array indices (the form
    /// serde errors print) matches the first indexed path it abbreviates.
    #[must_use]
    pub fn get(&self, key_path: &str) -> Option<Location> {
        if let Some(location) = self.locations.get(key_path) {
            return Some(*location);
        }
        self.locations
            .iter()
            .filter(|(candidate, _)| strip_indices(candidate) == key_path)
            .map(|(_, location)| *location)
            .min()
    }

    /// Number of recorded paths.
    #[must_use]
    pub fn len(&self) -> usize {
        self.locations.len()
    }

    /// Whether no path was recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.locations.is_empty()
    }
}
