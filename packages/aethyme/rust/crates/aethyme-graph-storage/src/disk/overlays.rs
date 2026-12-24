//! Overlay fragments on disk.

use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;

use super::atomic::{atomic_write, read_file};
use crate::layout::{InvalidPath, overlay_path, validate_module_name};
use crate::overlay::{
    OverlayDecodeError, OverlayEncodeError, OverlayFragment, read_overlay_bytes,
    write_overlay_bytes,
};

/// Write an OverlayFragment to its canonical location under
/// `<repo>/.aethyme/graph/_overlays/<kind>.bin`. Creates parent
/// directories as needed; atomic-renames into place.
///
/// The `kind` parameter is the on-disk filename and MUST equal
/// `overlay.kind()` — passing them as separate args is a deliberate
/// belt-and-braces check, since the kind is also embedded in the
/// payload bytes for decode-time provenance. Producers should pass
/// the same literal both places.
pub fn write_overlay<P: Serialize>(
    repo_root: &Path,
    kind: &str,
    overlay: &OverlayFragment<P>,
) -> Result<PathBuf, OverlayWriteError> {
    validate_module_name(kind).map_err(OverlayWriteError::Path)?;
    let bytes = write_overlay_bytes(overlay).map_err(OverlayWriteError::Encode)?;
    let target = overlay_path(repo_root, kind);
    atomic_write(repo_root, &target, &bytes).map_err(OverlayWriteError::Io)?;
    Ok(target)
}

/// Read an OverlayFragment from its canonical location, verifying
/// that the embedded kind matches the filename and the producer logic
/// version matches the caller's nonempty expectation. A mismatch refuses
/// the read without modifying or deleting the stale overlay.
///
/// The caller must supply the payload type `P` they expect — there
/// is no runtime registry mapping kinds to payload types, by design
/// (see `overlay.rs` module docs). A `KindMismatch` decode error
/// means either the wrong `P` was supplied or the file was renamed
/// out from under us.
pub fn read_overlay<P: DeserializeOwned>(
    repo_root: &Path,
    kind: &str,
    expected_producer_version: &str,
) -> Result<OverlayFragment<P>, OverlayReadError> {
    validate_module_name(kind).map_err(OverlayReadError::Path)?;
    let target = overlay_path(repo_root, kind);
    let bytes = read_file(&target).map_err(OverlayReadError::Io)?;
    read_overlay_bytes(&bytes, kind, expected_producer_version).map_err(OverlayReadError::Decode)
}

#[derive(Debug)]
pub enum OverlayWriteError {
    Path(InvalidPath),
    Encode(OverlayEncodeError),
    Io(io::Error),
}

impl std::fmt::Display for OverlayWriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Path(e) => write!(f, "overlay write: {e}"),
            Self::Encode(e) => write!(f, "overlay write: {e}"),
            Self::Io(e) => write!(f, "overlay write I/O: {e}"),
        }
    }
}

impl std::error::Error for OverlayWriteError {}

#[derive(Debug)]
pub enum OverlayReadError {
    Path(InvalidPath),
    Decode(OverlayDecodeError),
    Io(io::Error),
}

impl std::fmt::Display for OverlayReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Path(e) => write!(f, "overlay read: {e}"),
            Self::Decode(e) => write!(f, "overlay read: {e}"),
            Self::Io(e) => write!(f, "overlay read I/O: {e}"),
        }
    }
}

impl std::error::Error for OverlayReadError {}
