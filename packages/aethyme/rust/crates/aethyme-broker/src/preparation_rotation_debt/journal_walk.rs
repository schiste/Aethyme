//! What the journal says while the tree is walked.

use super::*;

/// The root identity the journal holds this cache root's rows under, for a
/// caller that walks the journal before recovering each repository (the gc
/// cache sweep). Normally the live identity. When the journal root row names
/// an older identity of the same root directory (same inode, another
/// filesystem key) and debt rows are pending under it, those rows stay under
/// the saved identity until each debt completes, so the walk must use it.
/// This only routes the walk: it grants nothing, and each repository's
/// recovery re-proves the volume under its own lease before acting.
pub(crate) fn journal_root_identity_for_walk(
    resource_db: &Path,
    cache_root: &Path,
    live: Option<&[u8]>,
) -> Option<Vec<u8>> {
    let live = live?;
    let Ok(Some(state)) =
        super::super::rotation_journal::root_volume_state(resource_db, cache_root)
    else {
        return Some(live.to_vec());
    };
    if state.saved_identity == live || state.debt_rows == 0 {
        return Some(live.to_vec());
    }
    match (
        decode_directory_identity(&state.saved_identity),
        decode_directory_identity(live),
    ) {
        (Ok(saved), Ok(live_identity))
            if saved.inode == live_identity.inode && !saved.same_filesystem(&live_identity) =>
        {
            Some(state.saved_identity)
        }
        _ => Some(live.to_vec()),
    }
}

/// Pre-check a journal payload before a walk takes the repository's lease.
/// Under the live root identity this is [`RotationDebt::from_journal_payload`].
/// Under a saved identity (see [`journal_root_identity_for_walk`]) the debt
/// must be well formed, belong to `repository` and name exactly that saved
/// identity; whether it still names the live root is decided by the
/// repository's recovery, which re-proves the volume. Never authority.
pub(crate) fn check_journal_payload_for_walk(
    cache_root: &Path,
    repository: &str,
    payload: &[u8],
    journal_root_identity: &[u8],
) -> io::Result<()> {
    let live = identity_for_directory(&open_cache_root(cache_root)?)?.encode()?;
    if live == journal_root_identity {
        return RotationDebt::from_journal_payload(cache_root, repository, payload).map(drop);
    }
    let debt: RotationDebt = serde_json::from_slice(payload)
        .map_err(|error| invalid_record(&format!("journal rotation debt is malformed: {error}")))?;
    debt.validate()?;
    if debt.repository != repository
        || debt.cache_root.encode()? != journal_root_identity
        || encode(&debt)? != payload
    {
        return Err(invalid_record(
            "journal rotation debt does not match its repository or saved cache root",
        ));
    }
    Ok(())
}

/// The retired-store name of `repository`'s committed in-cache rotation
/// record, for diagnostics only (labels and remaining-entry counts). The
/// record must be well formed, belong to `repository` and name this cache
/// root's inode; its filesystem key is not compared, because a renumbered
/// record that recovery will re-prove must not read as refused here. Never
/// authority for any mutation.
pub(crate) fn recorded_retired_component(
    cache_root: &Path,
    repository: &str,
) -> io::Result<Option<String>> {
    let root = open_cache_root(cache_root)?;
    let live = identity_for_directory(&root)?;
    let Some(file) = read_component(
        root.as_raw_fd(),
        &RotationDebt::record_component(repository)?,
    )?
    else {
        return Ok(None);
    };
    let debt: RotationDebt = serde_json::from_slice(&file.bytes)
        .map_err(|error| invalid_record(&format!("rotation witness is malformed: {error}")))?;
    debt.validate()?;
    if debt.repository != repository
        || !debt.cache_root.same_inode(&live)
        || encode(&debt)? != file.bytes
    {
        return Err(invalid_record(
            "rotation witness does not match its location",
        ));
    }
    Ok(Some(debt.retired_component))
}
