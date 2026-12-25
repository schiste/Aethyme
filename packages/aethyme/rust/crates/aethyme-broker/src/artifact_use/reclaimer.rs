//! Taking the reclaim lock and reading the markers that block it.

use super::*;

/// Make a bounded, nonblocking exclusive attempt for a future reclaimer. Any
/// marker, malformed entry, cap overflow, or I/O error must retain the
/// checkout; this function never deletes or repairs markers. Non-Unix
/// targets return `ProtocolUnavailable` permanently, regardless of inventory.
pub(crate) fn try_artifact_use_reclaimer(
    primary_root: &Path,
    checkout_root: &Path,
) -> io::Result<ArtifactUseReclaimTry> {
    if !cfg!(unix) {
        return Ok(ArtifactUseReclaimTry::Blocked(
            ArtifactUseReclaimBlock::ProtocolUnavailable,
        ));
    }
    let locations = ArtifactUseLocations::resolve(primary_root, checkout_root)?;
    let Some(lock) = locations.try_exclusive_checkout_lock()? else {
        return Ok(ArtifactUseReclaimTry::Blocked(
            ArtifactUseReclaimBlock::Contended,
        ));
    };
    locations.require_unchanged()?;
    let (markers, legacy_device_renumbered) = read_marker_inventory(&locations)?;
    locations.require_unchanged()?;
    for _ in 0..legacy_device_renumbered {
        crate::phase_telemetry::add("artifact_use_marker_legacy_device_renumber", Duration::ZERO);
    }
    if markers.is_empty() {
        Ok(ArtifactUseReclaimTry::Acquired(ArtifactUseReclaimer {
            _lock: lock,
        }))
    } else {
        Ok(ArtifactUseReclaimTry::Blocked(
            ArtifactUseReclaimBlock::UnknownProducer {
                markers,
                legacy_device_renumbered,
            },
        ))
    }
}

/// Every marker in the checkout's inventory, plus how many of them matched
/// only through rule [`LEGACY_MARKER_DEVICE_RENUMBER_RULE`].
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn read_marker_inventory(
    locations: &ArtifactUseLocations,
) -> io::Result<(Vec<ArtifactUseMarker>, usize)> {
    let directory_metadata = match fs::symlink_metadata(&locations.marker_dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker directory disappeared during inventory; retain the checkout",
            ));
        }
        Err(error) => return Err(error),
    };
    if !directory_metadata.file_type().is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "artifact-use marker path is not a real directory",
        ));
    }
    locations.ensure_marker_dir()?;

    let entries = fs::read_dir(&locations.marker_dir)?;
    let mut markers = Vec::new();
    let mut legacy_device_renumbered = 0_usize;
    let mut count = 0_usize;
    for entry in entries {
        let entry = entry?;
        count += 1;
        if count > MAX_MARKERS_PER_CHECKOUT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker inventory exceeded its cap; retain the checkout",
            ));
        }
        let name = entry.file_name().into_string().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker inventory contains a non-UTF-8 name",
            )
        })?;
        let Some(nonce) = name.strip_suffix(".json") else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unexpected artifact-use marker entry {name:?}"),
            ));
        };
        if nonce.is_empty() || nonce.contains('/') || nonce.contains('\\') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker has an invalid nonce filename",
            ));
        }
        let path = entry.path();
        let marker = read_marker_file(&path)?;
        let device_renumbered = locations.inventory_marker_for(&marker)?;
        if marker.nonce != nonce {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker nonce does not match its filename",
            ));
        }
        if device_renumbered {
            legacy_device_renumbered += 1;
        }
        markers.push(marker);
    }
    Ok((markers, legacy_device_renumbered))
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn read_marker_file(path: &Path) -> io::Result<ArtifactUseMarker> {
    let mut file = open_existing_nofollow(path)?;
    super::super::verify_named_lock_file(path, &file)?;
    let before = file.metadata()?;
    if before.len() > MAX_MARKER_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "artifact-use marker exceeds its bounded record size",
        ));
    }
    let mut bytes = Vec::with_capacity(before.len() as usize);
    (&mut file)
        .take(MAX_MARKER_BYTES + 1)
        .read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    super::super::verify_named_lock_file(path, &file)?;
    if before.len() != after.len() || bytes.len() as u64 != after.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "artifact-use marker changed while it was read",
        ));
    }
    serde_json::from_slice(&bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}
