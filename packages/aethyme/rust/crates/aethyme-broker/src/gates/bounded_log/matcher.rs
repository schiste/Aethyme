//! Matching patterns over a stream.

use super::*;

#[derive(Default)]
pub(super) struct PatternMatcher {
    pub(super) state: u16,
    pub(super) matched: u64,
    pub(super) timeout_state: u16,
    pub(super) saw_test_timeout_text: bool,
}

impl PatternMatcher {
    pub(super) fn feed(&mut self, bytes: &[u8]) {
        let dfa = classifier_dfa();
        let timeout_dfa = non_cacheable_test_timeout_dfa();
        for byte in bytes {
            let folded = byte.to_ascii_lowercase();
            self.state = if folded.is_ascii() {
                dfa.nodes[self.state as usize].transitions[folded as usize]
            } else {
                0
            };
            self.matched |= dfa.nodes[self.state as usize].outputs;
            self.timeout_state = if folded.is_ascii() {
                timeout_dfa.nodes[self.timeout_state as usize].transitions[folded as usize]
            } else {
                0
            };
            self.saw_test_timeout_text |=
                timeout_dfa.nodes[self.timeout_state as usize].outputs != 0;
        }
    }

    pub(super) fn matched_patterns(&self) -> Vec<&'static str> {
        CLASSIFIER_PATTERNS
            .iter()
            .enumerate()
            .filter_map(|(index, pattern)| {
                (self.matched & (1u64 << index) != 0).then_some(*pattern)
            })
            .collect()
    }

    pub(super) fn saw_test_timeout_text(&self) -> bool {
        self.saw_test_timeout_text
    }
}
