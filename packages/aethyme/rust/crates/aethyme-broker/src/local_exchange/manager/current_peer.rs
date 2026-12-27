//! The peer as currently appointed.

use super::*;

pub(super) struct CurrentPeer<'a> {
    pub(super) lease: Box<dyn NativeAuthorizationLease + 'a>,
    pub(super) _local: Guard,
    pub(super) _archive: ArchiveUse,
    pub(super) deadline: i64,
}

impl CurrentPeer<'_> {
    pub(super) fn check(&self) -> Result<(), ExchangeError> {
        self.lease.check_current()?;
        let t = now()?;
        if t >= self.lease.valid_until_ms() || t >= self.deadline {
            return Err(ExchangeError::Expired);
        }
        Ok(())
    }

    pub(super) fn check_in(
        &self,
        conn: &rusqlite::Connection,
        peer: &AppointedPeer<'_>,
    ) -> Result<(), ExchangeError> {
        let (body, epoch, enabled): (Vec<u8>, String, bool) = conn.query_row(
            "SELECT body,epoch,enabled FROM local_exchange_bindings WHERE id=?1",
            [peer.id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let record = canonical(
            &BINDING,
            &BindingBody {
                epoch: peer.epoch.as_str(),
                peer: &peer.spec,
            },
        )?;
        if !enabled
            || epoch != peer.epoch.as_str()
            || record.id() != peer.id
            || body != record.canonical_bytes()
        {
            return Err(ExchangeError::Forbidden);
        }
        self.check()
    }

    pub(super) fn visible(&self, spec: &PeerSpec, packet: &Metadata) -> Result<(), ExchangeError> {
        packet.validate()?;
        if !self.lease.visible(packet) {
            return Err(ExchangeError::Forbidden);
        }
        if let Scope::Paths(paths) = &spec.scope {
            match packet {
                Metadata::Contribution { scope, .. } if paths_within_peer_scope(paths, scope) => {}
                Metadata::RevisionContribution { scope, .. }
                    if paths_within_peer_scope(paths, scope) => {}
                _ => return Err(ExchangeError::Forbidden),
            }
        }
        Ok(())
    }
}

pub(super) fn current<'a>(
    store: &mut CollaborationStore,
    peer: &'a AppointedPeer<'a>,
) -> Result<CurrentPeer<'a>, ExchangeError> {
    let local = authority::guard(store, &peer.epoch)?;
    let use_archive = gc::archive_use(store)?;
    let (body, epoch, enabled): (Vec<u8>, String, bool) = store.read_connection().query_row(
        "SELECT body,epoch,enabled FROM local_exchange_bindings WHERE id=?1",
        [peer.id.as_str()],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let rec = canonical(
        &BINDING,
        &BindingBody {
            epoch: peer.epoch.as_str(),
            peer: &peer.spec,
        },
    )?;
    if !enabled
        || body != rec.canonical_bytes()
        || rec.id() != peer.id
        || epoch != peer.epoch.as_str()
    {
        return Err(ExchangeError::Forbidden);
    }
    if peer.adapter.profile() != peer.spec.profile
        || peer.adapter.service_id() != peer.spec.service_id
    {
        return Err(ExchangeError::Unsupported);
    }
    let deadline = now()?
        .checked_add(i64::from(peer.spec.deadline_seconds) * 1000)
        .ok_or(ExchangeError::Limit)?;
    let result = (|| {
        let lease = peer.adapter.authorize(&peer.spec, &peer.id)?;
        let stream = lease.stream();
        stream.validate()?;
        if stream.binding != peer.id.as_str()
            || stream.reader != peer.spec.reader
            || stream.scope_digest != scope_id(&peer.spec)?.as_str()
        {
            return Err(ExchangeError::Stale);
        }
        let proof = CurrentPeer {
            lease,
            _local: local,
            _archive: use_archive,
            deadline,
        };
        proof.check()?;
        Ok(proof)
    })();
    if result.as_ref().err().is_some_and(is_revocation) {
        revoke(store, &peer.id)?;
    }
    result
}
