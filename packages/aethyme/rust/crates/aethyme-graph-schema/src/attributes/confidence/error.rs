//! The out-of-range confidence error.

use super::Confidence;

/// Returned by [`Confidence::from_milli`] when the input exceeds
/// 1000.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfidenceOutOfRange {
    pub(super) given: u16,
}

impl ConfidenceOutOfRange {
    pub const fn given(self) -> u16 {
        self.given
    }
}

impl std::fmt::Display for ConfidenceOutOfRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Confidence value {} out of range; valid range is 0..={}",
            self.given,
            Confidence::MAX_MILLI,
        )
    }
}

impl std::error::Error for ConfidenceOutOfRange {}
