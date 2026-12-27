//! The same-volume rule for durable records.

/// The same-volume rule for durable records: stable identifiers decide when
/// both sides carry one; otherwise the device numbers must match exactly, so
/// an unknown identifier is never weaker than the device comparison.
pub(crate) fn same_volume(
    saved_uuid: Option<[u8; 16]>,
    saved_device: u64,
    live_uuid: Option<[u8; 16]>,
    live_device: u64,
) -> bool {
    match (saved_uuid, live_uuid) {
        (Some(saved), Some(live)) => saved == live,
        _ => saved_device == live_device,
    }
}
