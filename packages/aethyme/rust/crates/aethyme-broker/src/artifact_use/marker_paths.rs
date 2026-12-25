//! Marker paths and the volume evidence recorded in new markers.

use super::*;

impl ArtifactUseLocations {
    pub(super) fn marker_for(&self, marker: &ArtifactUseMarker) -> io::Result<()> {
        if let Some(reason) = marker_identity_mismatch(self, marker, LegacyDevicePolicy::Exact) {
            return Err(invalid_marker(reason));
        }
        Ok(())
    }

    /// Validate one marker found by a collector's inventory. Returns true
    /// when a schema-1 marker matched this checkout through rule
    /// [`LEGACY_MARKER_DEVICE_RENUMBER_RULE`]: every path, inode, key and
    /// schema check holds, and only its saved device numbers differ from
    /// today's mount. Such a marker still blocks the collector.
    pub(super) fn inventory_marker_for(&self, marker: &ArtifactUseMarker) -> io::Result<bool> {
        if let Some(reason) = marker_identity_mismatch(self, marker, LegacyDevicePolicy::Inventory)
        {
            return Err(invalid_marker(reason));
        }
        Ok(marker.schema_version == LEGACY_MARKER_SCHEMA_VERSION
            && (marker.primary_device != self.primary_identity.device
                || marker.checkout_device != self.checkout_identity.device))
    }

    pub(super) fn new_marker_volume_evidence(&self) -> (u32, Option<[u8; 16]>, Option<[u8; 16]>) {
        match (self.primary_volume_uuid, self.checkout_volume_uuid) {
            (Some(primary), Some(checkout))
                if stable_volume_uuid_is_nonzero(&primary)
                    && stable_volume_uuid_is_nonzero(&checkout) =>
            {
                (STABLE_MARKER_SCHEMA_VERSION, Some(primary), Some(checkout))
            }
            _ => (LEGACY_MARKER_SCHEMA_VERSION, None, None),
        }
    }
}
