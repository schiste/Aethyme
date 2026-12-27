//! Read access to an overlay envelope.

use super::OverlayFragment;

impl<P> OverlayFragment<P> {
    /// The overlay kind. Same string as the on-disk filename
    /// (without the `.bin` extension).
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// The wire-format version this overlay was written with.
    pub fn schema_version(&self) -> u32 {
        self.schema_version
    }

    /// The producer's logic version.
    pub fn producer_version(&self) -> &str {
        &self.producer_version
    }

    /// The kind-specific payload (borrowed).
    pub fn payload(&self) -> &P {
        &self.payload
    }
}
