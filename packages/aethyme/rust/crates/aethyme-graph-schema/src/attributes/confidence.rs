//! Integer milli-unit confidence scores.

use serde::{Deserialize, Deserializer, Serialize};

mod error;
pub use error::ConfidenceOutOfRange;

/// A heuristic confidence score in integer milli-units.
///
/// Range: 0 (no confidence) to 1000 (full confidence). Integer
/// representation rather than `f32` / `f64` to preserve byte-level
/// determinism in fragment serialization — floating-point arithmetic
/// produces platform-specific bit patterns, which would break the
/// "byte-identical fragments on every machine" guarantee from the
/// schema doc §5.4.
///
/// Constructed via [`Confidence::from_milli`], which validates the
/// 0–1000 range. The [`Confidence::ZERO`] and [`Confidence::FULL`]
/// constants cover the two endpoints; intermediate values come from
/// the indexer's heuristic scoring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct Confidence(u16);

impl Confidence {
    /// 0 milli-units. No confidence in the underlying fact.
    pub const ZERO: Self = Confidence(0);

    /// 1000 milli-units. Full confidence (parsed directly from
    /// structure, no heuristic involved).
    pub const FULL: Self = Confidence(1000);

    /// Upper bound — confidences greater than this are rejected.
    pub const MAX_MILLI: u16 = 1000;

    /// Construct a confidence from a milli-unit value. Returns
    /// [`ConfidenceOutOfRange`] if the value exceeds 1000.
    pub const fn from_milli(value: u16) -> Result<Self, ConfidenceOutOfRange> {
        if value > Self::MAX_MILLI {
            return Err(ConfidenceOutOfRange { given: value });
        }
        Ok(Confidence(value))
    }

    /// The raw milli-unit value (0–1000).
    pub const fn as_milli(self) -> u16 {
        self.0
    }
}

impl<'de> Deserialize<'de> for Confidence {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // Match Serialize's transparent shape but enforce the range
        // invariant on the way in. Without this, a malformed shard
        // could carry Confidence(65535).
        let raw = <u16 as Deserialize>::deserialize(d)?;
        Confidence::from_milli(raw).map_err(serde::de::Error::custom)
    }
}

impl std::fmt::Display for Confidence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.0, Self::MAX_MILLI)
    }
}
