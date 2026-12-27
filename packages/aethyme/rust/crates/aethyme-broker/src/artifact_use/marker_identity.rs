//! Whether a marker still names the checkout objects on disk.

use super::*;

pub(super) fn marker_identity_mismatch(
    locations: &ArtifactUseLocations,
    marker: &ArtifactUseMarker,
    legacy_devices: LegacyDevicePolicy,
) -> Option<&'static str> {
    marker_identity_mismatch_for(locations, marker, legacy_devices, CheckoutObject::Live)
}

pub(super) fn marker_identity_mismatch_for(
    locations: &ArtifactUseLocations,
    marker: &ArtifactUseMarker,
    legacy_devices: LegacyDevicePolicy,
    checkout_object: CheckoutObject,
) -> Option<&'static str> {
    let schema_mismatch = match marker.schema_version {
        LEGACY_MARKER_SCHEMA_VERSION
            if marker.primary_volume_uuid.is_none() && marker.checkout_volume_uuid.is_none() =>
        {
            None
        }
        LEGACY_MARKER_SCHEMA_VERSION => {
            Some("artifact-use marker schema 1 must not contain stable volume UUIDs")
        }
        STABLE_MARKER_SCHEMA_VERSION => {
            match (marker.primary_volume_uuid, marker.checkout_volume_uuid) {
                (Some(primary), Some(checkout))
                    if stable_volume_uuid_is_nonzero(&primary)
                        && stable_volume_uuid_is_nonzero(&checkout) =>
                {
                    None
                }
                _ => Some("artifact-use marker schema 2 requires two nonzero stable volume UUIDs"),
            }
        }
        _ => Some("artifact-use marker schema version is unsupported"),
    };
    if let Some(reason) = schema_mismatch {
        return Some(reason);
    }

    let Some(primary_root) = locations.primary_root.to_str() else {
        return Some("artifact-use primary root path is not representable as UTF-8");
    };
    if marker.primary_root != primary_root {
        return Some("artifact-use marker primary root path does not match");
    }
    if marker.primary_inode != locations.primary_identity.inode {
        return Some("artifact-use marker primary root inode does not match");
    }
    let Some(checkout_root) = locations.checkout_root.to_str() else {
        return Some("artifact-use checkout root path is not representable as UTF-8");
    };
    if marker.checkout_root != checkout_root {
        return Some("artifact-use marker checkout root path does not match");
    }
    let (expected_checkout_inode, retired_checkout_device) = match checkout_object {
        CheckoutObject::Live => (locations.checkout_identity.inode, None),
        CheckoutObject::Retired { device, inode } => (inode, Some(device)),
    };
    if marker.checkout_inode != expected_checkout_inode {
        return Some("artifact-use marker checkout root inode does not match");
    }
    // The witness and the marker both saved the retired object's device
    // number while it existed, so they must agree exactly.
    if retired_checkout_device.is_some_and(|device| marker.checkout_device != device) {
        return Some("artifact-use marker checkout root device does not match its retired witness");
    }
    if marker.checkout_key != locations.checkout_key {
        return Some("artifact-use marker checkout key does not match");
    }

    match marker.schema_version {
        LEGACY_MARKER_SCHEMA_VERSION => {
            let (check_primary, check_checkout) = match legacy_devices {
                LegacyDevicePolicy::Exact => (true, true),
                LegacyDevicePolicy::Review {
                    checkout_device_witnessed,
                } => (false, !checkout_device_witnessed),
                LegacyDevicePolicy::Inventory => (false, false),
            };
            if check_primary && marker.primary_device != locations.primary_identity.device {
                return Some("artifact-use marker primary root device does not match");
            }
            if check_checkout
                && retired_checkout_device.is_none()
                && marker.checkout_device != locations.checkout_identity.device
            {
                return Some("artifact-use marker checkout root device does not match");
            }
        }
        STABLE_MARKER_SCHEMA_VERSION => {
            if marker.primary_volume_uuid != locations.primary_volume_uuid {
                return Some("artifact-use marker primary stable volume UUID does not match");
            }
            if marker.checkout_volume_uuid != locations.checkout_volume_uuid {
                return Some("artifact-use marker checkout stable volume UUID does not match");
            }
        }
        _ => return Some("artifact-use marker schema version is unsupported"),
    }

    if marker.nonce.is_empty() {
        return Some("artifact-use marker nonce is empty");
    }
    if marker.session_id < 0 {
        return Some("artifact-use marker session ID is invalid");
    }
    if marker.invocation_id.is_empty() {
        return Some("artifact-use marker invocation ID is empty");
    }
    None
}
