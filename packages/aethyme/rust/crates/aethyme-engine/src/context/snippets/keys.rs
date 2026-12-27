//! Assigning unique snippet keys.

use super::*;

impl KeyAssigner {
    pub(super) fn new() -> Self {
        Self { next: b'a' }
    }

    pub(super) fn next(&mut self) -> Option<String> {
        if self.next > b'z' {
            return None;
        }
        let key = (self.next as char).to_string();
        self.next += 1;
        Some(key)
    }
}
