//! Appointing a peer.

use super::*;

/// Appointed operator code and an actual Local authority epoch. This handle
/// cannot be deserialized from a peer's record, a backup or a cached cursor.
pub struct AppointedPeer<'a> {
    pub(super) id: RecordId,
    pub(super) spec: PeerSpec,
    pub(super) epoch: Epoch,
    pub(super) adapter: &'a dyn TrustedPeer,
}

impl AppointedPeer<'_> {
    pub fn id(&self) -> &RecordId {
        &self.id
    }

    pub fn spec(&self) -> &PeerSpec {
        &self.spec
    }
}

/// Opt-in appointment pins the adapter's service identity and profile. No peer
/// is created by opening the collaboration store or by receiving a packet.
pub fn appoint<'a>(
    store: &mut CollaborationStore,
    spec: PeerSpec,
    adapter: &'a dyn TrustedPeer,
) -> Result<AppointedPeer<'a>, ExchangeError> {
    spec.validate()?;
    if adapter.profile() != spec.profile || adapter.service_id() != spec.service_id {
        return Err(ExchangeError::Unsupported);
    }
    let (epoch, _guard) = operator_guard(store)?;
    let _archive = gc::archive_use(store)?;
    let record = canonical(
        &BINDING,
        &BindingBody {
            epoch: epoch.as_str(),
            peer: &spec,
        },
    )?;
    let digest = archive::put_object(store, &record.canonical_bytes())?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_exchange_bindings WHERE id=?1)",
        [record.id().as_str()],
        |r| r.get(0),
    )?;
    if !exists {
        let count: i64 = tx.query_row("SELECT count(*) FROM local_exchange_bindings", [], |r| {
            r.get(0)
        })?;
        if count >= MAX_BINDINGS {
            return Err(ExchangeError::Limit);
        }
        tx.execute(
            "INSERT INTO local_exchange_bindings(id,epoch,body,enabled) VALUES(?1,?2,?3,1)",
            params![
                record.id().as_str(),
                epoch.as_str(),
                record.canonical_bytes()
            ],
        )?;
        pin(&tx, &digest, record.id().as_str())?;
    }
    tx.commit()?;
    Ok(AppointedPeer {
        id: record.id(),
        spec,
        epoch,
        adapter,
    })
}
