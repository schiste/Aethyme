//! The composition state a request is about.

use super::*;

impl ResolutionRequest {
    /// Every contribution the accumulator already contains, in order.
    pub fn contents(&self) -> &[GroupMember] {
        &self.contents
    }

    pub fn trigger(&self) -> &Trigger {
        &self.trigger
    }

    pub fn baseline(&self) -> &RetainedSnapshot {
        &self.baseline
    }

    /// The state the proposal applies to: the composition before the
    /// conflicting step, or the failing candidate itself.
    pub fn accumulator(&self) -> &RetainedSnapshot {
        &self.accumulator
    }
}
