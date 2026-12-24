//! Publishing and inspecting a transport.

use super::*;

pub fn publish(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    carrier: &GitCarrier,
    broker: &mut Broker,
    id: &RecordId,
) -> Result<Dispatch, TransportError> {
    let _authority = target::authorize(store, owner)?;
    let intent = load(store, id)?;
    carrier.check_broker(broker)?;
    route(carrier, &intent)?;
    current(store, owner, &intent)?;
    source(store, carrier, &intent)?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let uncertain:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM local_source_transports WHERE peer=?1 AND destination=?2 AND dispatched=1 AND observation IN ('unobserved','unavailable') AND intent<>?3)",params![intent.spec.peer,intent.spec.destination,id.as_str()],|r|r.get(0))?;
    if uncertain {
        return Err(TransportError::Unresolved);
    }
    if tx.execute(
        "UPDATE local_source_transports SET dispatched=1,observation='unobserved',receipt=NULL,operation=NULL,write_outcome=NULL WHERE intent=?1 AND dispatched=0",
        [id.as_str()],
    )? != 1
    {
        return Err(TransportError::AlreadyDispatched);
    }
    tx.commit()?;
    let _control = rusqlite::Transaction::new_unchecked(
        store.read_connection(),
        TransactionBehavior::Immediate,
    )?;
    current(store, owner, &intent)?;
    let args = push_args(carrier, &intent);
    let result = broker.run_coordinated_operation_at_with_hooks(
        carrier.command(&intent, args),
        carrier.repo.root(),
        QueueWait::Seconds(carrier.timeout),
        || {
            route(carrier, &intent)
                .and_then(|()| current(store, owner, &intent))
                .map_err(|e| e.to_string())
        },
        |_, _| Ok(None),
    );
    match result {
        Ok(report) => {
            store.read_connection().execute(
                "UPDATE local_source_transports SET operation=?2,write_outcome=?3 WHERE intent=?1",
                params![
                    id.as_str(),
                    report.operation.id,
                    report.operation.status.as_str()
                ],
            )?;
            _control.commit()?;
            Ok(Dispatch {
                operation: report.operation.id,
                outcome: report.operation.status,
            })
        }
        Err(e) => Err(e.into()),
    }
}

/// Inspect the actual exact push endpoint, then fetch that advertised object
/// without writing tracking refs or FETCH_HEAD. Current availability is separate
/// from the historical write outcome; absence does not prove a write never ran.
/// This does not reconcile a broker ambiguity on an operator's behalf.
pub fn inspect(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    carrier: &GitCarrier,
    broker: &mut Broker,
    id: &RecordId,
) -> Result<Receipt, TransportError> {
    let _authority = target::authorize(store, owner)?;
    let intent = load(store, id)?;
    carrier.check_broker(broker)?;
    route(carrier, &intent)?;
    // Historical observations may be collected after stop, but cannot dispatch.
    if intent.spec.project != store.project().as_str()
        || intent.spec.target != owner.target()
        || intent.spec.issuer != owner.issuer()
        || intent.spec.epoch != owner.authority_epoch().as_str()
    {
        return Err(TransportError::Invalid(
            "historical observation owner or epoch".into(),
        ));
    }
    let _control = rusqlite::Transaction::new_unchecked(
        store.read_connection(),
        TransactionBehavior::Immediate,
    )?;
    let op = find_operation(store, broker, carrier, &intent)?;
    let observed = crate::git::with_git_deadline(Duration::from_secs(carrier.timeout), || {
        carrier
            .repo
            .remote_fetch_ref_oids(&carrier.remote, std::slice::from_ref(&carrier.destination))
    });
    let (observation, oid) = match observed {
        Ok(map) => match map.get(&carrier.destination).cloned().flatten() {
            Some(oid) if oid == intent.spec.commit => (Observation::Available, Some(oid)),
            Some(oid) => (Observation::Other, Some(oid)),
            None => (Observation::Absent, None),
        },
        Err(_) => (Observation::Unavailable, None),
    };
    let mut read_operation = None;
    let mut content_checked = false;
    let mut read_outcome = None;
    if observation == Observation::Available {
        let args = vec![
            "fetch".into(),
            "--no-write-fetch-head".into(),
            "--no-tags".into(),
            "--refmap=".into(),
            "--no-auto-gc".into(),
            "--no-recurse-submodules".into(),
            carrier.remote.clone(),
            intent.spec.commit.clone(),
        ];
        match broker.run_coordinated_operation_at_with_hooks(
            carrier.command(&intent, args),
            carrier.repo.root(),
            QueueWait::Seconds(carrier.timeout),
            || carrier.check().map_err(|e| e.to_string()),
            |_, _| Ok(None),
        ) {
            Ok(report) => {
                read_operation = Some(report.operation.id);
                read_outcome = Some(report.operation.status.as_str().into());
                if report.ok() && source(store, carrier, &intent).is_ok() {
                    content_checked = true;
                }
            }
            Err(_error) => {
                read_outcome = Some("admission_refused".into());
            }
        }
    }
    let s = ReceiptSpec {
        profile: PROFILE.into(),
        intent: id.to_string(),
        source: intent.spec.source.clone(),
        commit: intent.spec.commit.clone(),
        tree: intent.spec.tree.clone(),
        peer: intent.spec.peer.clone(),
        destination: intent.spec.destination.clone(),
        observation,
        observed_oid: oid,
        content_checked,
        write_operation: op.as_ref().map(|o| o.id),
        write_outcome: op.as_ref().map(|o| o.status.as_str().into()),
        read_operation,
        read_outcome,
    };
    let record = canonical(&RECEIPT_SCHEMA, &s)?;
    store.read_connection().execute(
        "INSERT OR IGNORE INTO local_source_transport_receipts VALUES (?1,?2,?3)",
        params![record.id().as_str(), id.as_str(), record.canonical_bytes()],
    )?;
    store.read_connection().execute(
        "UPDATE local_source_transports SET observation=?2,receipt=?3,write_outcome=?4,operation=?5 WHERE intent=?1",
        params![id.as_str(), observation.code(), record.canonical_bytes(),s.write_outcome,s.write_operation],
    )?;
    _control.commit()?;
    Ok(Receipt {
        id: record.id(),
        spec: s,
    })
}

pub(super) fn push_args(carrier: &GitCarrier, intent: &Intent) -> Vec<String> {
    vec![
        "push".into(),
        "--porcelain".into(),
        format!(
            "--force-with-lease={}:{}",
            intent.spec.destination,
            intent.spec.expected_old.as_deref().unwrap_or("")
        ),
        carrier.remote.clone(),
        format!("{}:{}", intent.spec.commit, intent.spec.destination),
    ]
}
