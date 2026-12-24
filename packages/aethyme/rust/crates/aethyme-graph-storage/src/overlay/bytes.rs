//! The overlay envelope as bytes, and the checks a reader applies.

use serde::Serialize;
use serde::de::DeserializeOwned;

use super::{OverlayDecodeError, OverlayEncodeError, OverlayFragment};

/// Encode an OverlayFragment to bincode bytes.
///
/// Determinism: bincode produces stable bytes for a deterministic
/// input, and the wrapper fields (`kind`, `schema_version`,
/// `producer_version`) are scalar/string. Whether the *bytes* are
/// reproducible across machines therefore reduces entirely to
/// whether `P` itself serializes deterministically — i.e. whether
/// the payload's collections are sorted, its maps are
/// `BTreeMap`s rather than `HashMap`s, etc. Producers own that
/// discipline; see each per-kind payload type's docs.
pub fn write_overlay_bytes<P: Serialize>(
    overlay: &OverlayFragment<P>,
) -> Result<Vec<u8>, OverlayEncodeError> {
    bincode::serialize(overlay).map_err(|e| OverlayEncodeError::Bincode {
        message: e.to_string(),
    })
}

/// Decode bincode bytes into an OverlayFragment of the requested
/// payload type and verify the kind, schema, and producer logic version.
/// The expected producer version must be nonempty; comparison is exact.
/// A producer mismatch requires re-derivation, even if the payload parses.
///
/// The caller passes the expected `kind` so the decoder can fail
/// fast on a mismatch (e.g. a `_overlays/risks.bin` accidentally
/// decoded as a `StructureOverlay`). Schema-version mismatch
/// surfaces as [`OverlayDecodeError::SchemaVersionMismatch`] —
/// loud failure rather than silent compat, matching
/// [`read_fragment_bytes`](crate::read_fragment_bytes).
pub fn read_overlay_bytes<P: DeserializeOwned>(
    bytes: &[u8],
    expected_kind: &str,
    expected_producer_version: &str,
) -> Result<OverlayFragment<P>, OverlayDecodeError> {
    if expected_producer_version.is_empty() {
        return Err(OverlayDecodeError::EmptyExpectedProducerVersion);
    }
    let overlay: OverlayFragment<P> =
        bincode::deserialize(bytes).map_err(|e| OverlayDecodeError::Bincode {
            message: e.to_string(),
        })?;
    if overlay.schema_version() != OverlayFragment::<P>::SCHEMA_VERSION {
        return Err(OverlayDecodeError::SchemaVersionMismatch {
            expected: OverlayFragment::<P>::SCHEMA_VERSION,
            found: overlay.schema_version(),
        });
    }
    if overlay.kind() != expected_kind {
        return Err(OverlayDecodeError::KindMismatch {
            expected: expected_kind.into(),
            found: overlay.kind().into(),
        });
    }
    if overlay.producer_version() != expected_producer_version {
        return Err(OverlayDecodeError::ProducerVersionMismatch {
            expected: expected_producer_version.into(),
            found: overlay.producer_version().into(),
        });
    }
    Ok(overlay)
}
