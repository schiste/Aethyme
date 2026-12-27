//! Deciding a fetch's common directory.

use super::*;

/// The journal's saved common directory device differs from the live one,
/// and the volume UUID recorded with it names the live volume.
pub(crate) const FETCH_COMMON_REPROOF_VOLUME_UUID: &str = "volume_uuid";

/// Prefix of the reported reason when the volume evidence refuses a journal
/// whose path and inode match the live common Git directory.
pub(crate) const FETCH_COMMON_VOLUME_REFUSED: &str = "fetch_common_volume_refused";

const FETCH_COMMON_PATH_DIFFERS: &str = "the common Git directory path differs";

const FETCH_COMMON_INODE_DIFFERS: &str = "the common Git directory inode differs";

/// Refusals that name another object, which no volume evidence can change.
pub(super) const FETCH_COMMON_OBJECT_CONDITIONS: [&str; 2] =
    [FETCH_COMMON_PATH_DIFFERS, FETCH_COMMON_INODE_DIFFERS];

/// Decide whether a fetch journal names the live common Git directory.
/// `Ok(None)`: the saved device matches (the historical rule); `Ok(Some)`
/// names the rule that proves a renumbered device; `Err` names the first
/// condition that failed. The path and inode must always match. A device
/// number is assigned at mount time and macOS renumbers an external volume
/// when it returns in another disk slot, so a different device is accepted
/// only when the live volume UUID is known and equals the UUID recorded in
/// the journal. A journal recorded before UUIDs were (or on a platform with
/// none) keeps the exact device comparison: refusing there costs only the
/// precise outcome, since the repeatable-fetch resolution still closes the
/// operation as "fetch again". With equal devices, a recorded UUID that names
/// another volume is refused too: a different disk mounted in the same slot
/// can show the same device and inode numbers.
pub(super) fn fetch_common_directory_decision(
    journal: &FetchJournal,
    live_path: &Path,
    live_device: u64,
    live_inode: u64,
    live_volume: Option<[u8; 16]>,
) -> Result<Option<&'static str>, &'static str> {
    if journal.common_directory != live_path {
        return Err(FETCH_COMMON_PATH_DIFFERS);
    }
    if journal.common_inode != live_inode {
        return Err(FETCH_COMMON_INODE_DIFFERS);
    }
    if journal.common_device == live_device {
        return match (journal.common_volume_uuid, live_volume) {
            (Some(saved), Some(live)) if saved != live => Err(
                "the device matches but the volume UUID recorded for the common Git directory names another volume",
            ),
            _ => Ok(None),
        };
    }
    let Some(live_volume) = live_volume else {
        return Err("the common Git directory device differs and the live volume UUID is unknown");
    };
    let Some(saved_volume) = journal.common_volume_uuid else {
        return Err(
            "the common Git directory device differs and the journal predates volume UUIDs",
        );
    };
    if crate::volume_identity::same_volume(
        Some(saved_volume),
        journal.common_device,
        Some(live_volume),
        live_device,
    ) {
        Ok(Some(FETCH_COMMON_REPROOF_VOLUME_UUID))
    } else {
        Err(
            "the common Git directory device differs and its recorded volume UUID names another volume",
        )
    }
}
