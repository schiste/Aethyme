//! Assertions on the merged output of a finished invocation.

use super::InvokeResult;

impl InvokeResult {
    #[track_caller]
    pub fn assert_contains(&self, needle: &str) -> &Self {
        assert!(
            self.output.contains(needle),
            "expected output to contain {needle:?}:\n{}",
            self.output
        );
        self
    }

    #[track_caller]
    pub fn assert_lacks(&self, needle: &str) -> &Self {
        assert!(
            !self.output.contains(needle),
            "expected output NOT to contain {needle:?}:\n{}",
            self.output
        );
        self
    }
}
