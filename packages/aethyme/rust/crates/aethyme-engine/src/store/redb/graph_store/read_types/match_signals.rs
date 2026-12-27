//! Counting and merging symbol match signals.

use super::*;

impl SymbolMatchSignals {
    pub(in crate::store::redb::graph_store) fn signal_count(&self) -> u8 {
        self.exact as u8
            + self.case_insensitive as u8
            + self.prefix as u8
            + self.component as u8
            + self.path as u8
            + self.area as u8
            + self.basename as u8
    }

    pub(in crate::store::redb::graph_store) fn merge(&mut self, other: Self) {
        self.exact |= other.exact;
        self.case_insensitive |= other.case_insensitive;
        self.prefix |= other.prefix;
        self.component |= other.component;
        self.path |= other.path;
        self.area |= other.area;
        self.basename |= other.basename;
    }
}
