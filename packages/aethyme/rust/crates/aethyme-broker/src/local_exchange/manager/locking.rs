//! Peer scope paths, pins and the peer lock.

use super::*;

pub(super) fn paths_within_peer_scope(paths: &[String], packet_paths: &[String]) -> bool {
    !packet_paths.is_empty()
        && packet_paths.iter().all(|value| {
            paths.iter().any(|path| {
                value == path
                    || value
                        .strip_prefix(path)
                        .is_some_and(|rest| rest.starts_with('/'))
            })
        })
}

pub(super) fn pin(
    tx: &Transaction<'_>,
    digest: &ObjectDigest,
    holder: &str,
) -> Result<(), ExchangeError> {
    tx.execute("INSERT INTO object_pins(class,object_sha256,holder,created_ms) VALUES('cited_evidence',?1,?2,?3)",params![digest.hex(),holder,now()?])?;
    Ok(())
}

pub(super) fn peer_lock(
    store: &CollaborationStore,
    peer: &AppointedPeer<'_>,
) -> Result<ExclusiveFileLock, ExchangeError> {
    Ok(ExclusiveFileLock::acquire(open_lock_file(
        &store.project_dir().join(format!(
            "exchange-{}.lock",
            peer.id.as_str().trim_start_matches("sha256:")
        )),
    )?)?)
}
