//! Typed overlays through the store.

use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;

use super::FragmentStore;
use crate::disk::{OverlayReadError, OverlayWriteError, read_overlay, write_overlay};
use crate::overlay::OverlayFragment;

impl FragmentStore {
    /// Read a typed overlay fragment for the given kind and expected
    /// producer logic version. The expectation must be nonempty.
    ///
    /// The caller supplies the payload type `P` they expect; a
    /// `KindMismatch` from the decoder means either the wrong `P`
    /// was supplied or the file was tampered with. See
    /// [`OverlayFragment`] for the versioning contract.
    pub fn read_overlay<P: DeserializeOwned>(
        &self,
        kind: &str,
        expected_producer_version: &str,
    ) -> Result<OverlayFragment<P>, OverlayReadError> {
        read_overlay(&self.repo_root, kind, expected_producer_version)
    }

    /// Write a typed overlay fragment for the given kind. The kind
    /// must match `overlay.kind()`; the disk layer enforces this
    /// belt-and-braces.
    pub fn write_overlay<P: Serialize>(
        &self,
        kind: &str,
        overlay: &OverlayFragment<P>,
    ) -> Result<PathBuf, OverlayWriteError> {
        write_overlay(&self.repo_root, kind, overlay)
    }
}
