//! What an attempt exposes.

use super::*;

impl Attempt {
    pub fn reservation(&self) -> &RecordId {
        &self.reservation
    }

    pub fn number(&self) -> u32 {
        self.number
    }

    pub fn remaining(&self) -> Units {
        self.remaining
    }
}
