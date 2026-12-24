//! What an established mapping connects.

use super::*;

impl EstablishedWithinBinding {
    pub fn binding_record(&self) -> &RecordId {
        &self.binding_record
    }

    pub fn left_symbol_ref(&self) -> &RecordId {
        &self.left_symbol_ref
    }

    pub fn right_symbol_ref(&self) -> &RecordId {
        &self.right_symbol_ref
    }
}
