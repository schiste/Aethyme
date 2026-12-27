//! Unproven records and filesystem keys.

use super::*;

/// A record whose saved cache-root identity differs from the live root only
/// in its filesystem key (same inode) was saved before a device renumber that
/// no proof covers in this recovery. Refuse it with the condition the proof
/// failed on, if one was attempted, instead of a generic mismatch, so the
/// stall says what would unblock it. Counting is left to the recovery entry
/// point, so diagnostic reads stay silent.
pub(super) fn unproven_renumbered_record(
    recorded: &DirectoryIdentity,
    live: &DirectoryIdentity,
    record: &str,
) -> Option<io::Error> {
    if recorded.inode != live.inode || recorded.same_filesystem(live) {
        return None;
    }
    let condition = VOLUME_PROOF
        .with(|proof| proof.borrow().unproven)
        .unwrap_or(UNPROVEN_RECORD);
    Some(debt_volume_refusal(
        condition,
        format!(
            "{record} names this cache root under another device number \
             ({DEBT_REPROOF_REFUSED}: {condition})"
        ),
    ))
}

/// While a renumber proof is active, a record identity whose filesystem key
/// the proof does not cover, though its debt's is covered, was written under
/// a device number no recorded volume UUID binds (a second renumber whose
/// intermediate key record was lost). Refuse it with that reason instead of
/// a generic inconsistency.
pub(super) fn unproven_record_key(
    recorded: &DirectoryIdentity,
    debt_root: &DirectoryIdentity,
    record: &str,
) -> Option<io::Error> {
    let active = VOLUME_PROOF.with(|proof| proof.borrow().renumbered.is_some());
    if !active || recorded.same_filesystem(debt_root) {
        return None;
    }
    Some(debt_volume_refusal(
        RECORD_KEY_UNPROVEN,
        format!(
            "{record} names the cache root's volume under another device number \
             ({DEBT_REPROOF_REFUSED}: {RECORD_KEY_UNPROVEN})"
        ),
    ))
}

/// The filesystem key a [`RenumberedVolume`] stores, as the journal keeps it.
pub(super) fn filesystem_key_text(identity: &DirectoryIdentity) -> String {
    format!("{}:{}", identity.device, identity.filesystem_id)
}

pub(super) fn parse_filesystem_key(text: &str) -> Option<(u64, String)> {
    let (device, filesystem_id) = text.split_once(':')?;
    let device = device.parse().ok()?;
    (is_hex(filesystem_id, 2, 128) && filesystem_id.len().is_multiple_of(2))
        .then(|| (device, filesystem_id.to_owned()))
}
