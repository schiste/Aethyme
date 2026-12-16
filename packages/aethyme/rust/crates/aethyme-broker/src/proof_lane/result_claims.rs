//! The project-lane fields of `result.json`: `lane`, `state`,
//! `open_decisions` and `pinned_digest`. They are additive to
//! `aethyme.proof-result/v1`; a breeze result simply omits them. Nothing
//! the broker decides is read from them.

use serde::Deserialize;

use super::adapter::AdapterClaims;
use super::result::{ASSUMPTIONS_MAX, clamp};

#[derive(Debug, Clone, Default, Deserialize)]
pub(super) struct RawClaims {
    lane: Option<String>,
    state: Option<String>,
    #[serde(default)]
    open_decisions: Vec<String>,
    pinned_digest: Option<String>,
}

impl RawClaims {
    /// The claims with every string bounded, or `None` when there are none.
    pub(super) fn bounded(self) -> Option<AdapterClaims> {
        let any = self.lane.is_some()
            || self.state.is_some()
            || self.pinned_digest.is_some()
            || !self.open_decisions.is_empty();
        any.then(|| AdapterClaims {
            lane: self.lane.map(clamp),
            state: self.state.map(clamp),
            open_decisions: self
                .open_decisions
                .into_iter()
                .take(ASSUMPTIONS_MAX)
                .map(clamp)
                .collect(),
            pinned_digest: self.pinned_digest.map(clamp),
        })
    }
}
