//! Recorded operations and receipts.

use super::*;

impl Observation {
    pub(super) fn code(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Absent => "absent",
            Self::Other => "other",
            Self::Unavailable => "unavailable",
        }
    }
}

pub(super) fn find_operation(
    store: &CollaborationStore,
    broker: &Broker,
    carrier: &GitCarrier,
    intent: &Intent,
) -> Result<Option<crate::CoordinatedOperation>, TransportError> {
    let mut before = None;
    let mut found = None;
    let expected = push_args(carrier, intent);
    let saved: Option<i64> = store.read_connection().query_row(
        "SELECT operation FROM local_source_transports WHERE intent=?1",
        [intent.id.as_str()],
        |r| r.get(0),
    )?;
    if let Some(saved) = saved {
        let op = broker
            .store_ref()
            .coordinated_operation(saved)
            .map_err(crate::BrokerOpError::from)?
            .ok_or_else(|| {
                TransportError::Invalid(
                    "recorded native operation is missing; reconcile journal loss".into(),
                )
            })?;
        let args: Vec<String> = serde_json::from_str(&op.command_json)?;
        if op.provider != OperationProvider::Git
            || op.session_id != carrier.session
            || op.scope != scope(&intent.id)
            || op.repository != intent.spec.peer
            || args.get(1..) != Some(expected.as_slice())
        {
            return Err(TransportError::Invalid(
                "recorded native operation binding differs".into(),
            ));
        }
        return Ok(Some(op));
    }
    for _ in 0..128 {
        let page = broker
            .store_ref()
            .operation_history(&crate::OperationHistoryQuery {
                limit: 100,
                before_id: before,
                session_id: Some(carrier.session),
                provider: Some(OperationProvider::Git),
                ..Default::default()
            })
            .map_err(crate::BrokerOpError::from)?;
        for op in page.operations {
            if op.scope != scope(&intent.id) {
                continue;
            }
            let args: Vec<String> = serde_json::from_str(&op.command_json)?;
            if args.get(1).is_none_or(|a| a != "push") {
                continue;
            }
            if args.get(1..) != Some(expected.as_slice())
                || op.repository != intent.spec.peer
                || found.is_some()
            {
                return Err(TransportError::Invalid(
                    "conflicting or duplicate native publication journal".into(),
                ));
            }
            found = Some(op);
        }
        before = page.next_before_id;
        if before.is_none() {
            return Ok(found);
        }
    }
    Err(TransportError::Invalid(
        "operation history inspection exceeded finite page limit".into(),
    ))
}

/// Read a past receipt with canonical and index checks. This is history, never
/// current authority: callers must obtain new native provider evidence.
pub fn last_receipt(
    store: &CollaborationStore,
    id: &RecordId,
) -> Result<Option<Receipt>, TransportError> {
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let intent = load(store, id)?;
    let (observation, bytes): (String, Option<Vec<u8>>) = store.read_connection().query_row(
        "SELECT observation,receipt FROM local_source_transports WHERE intent=?1",
        [id.as_str()],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let Some(bytes) = bytes else {
        if observation != "unobserved" {
            return Err(TransportError::Invalid("missing receipt body".into()));
        }
        return Ok(None);
    };
    let record = Record::decode(&bytes, &[&RECEIPT_SCHEMA])
        .map_err(|e| TransportError::Invalid(e.to_string()))?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)?;
    let spec: ReceiptSpec = serde_json::from_value(value["spec"].clone())?;
    let archived: Option<Vec<u8>> = store
        .read_connection()
        .query_row(
            "SELECT body FROM local_source_transport_receipts WHERE receipt=?1 AND intent=?2",
            params![record.id().as_str(), id.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    let valid_observation = match spec.observation {
        Observation::Available => spec.observed_oid.as_deref() == Some(spec.commit.as_str()),
        Observation::Other => spec
            .observed_oid
            .as_ref()
            .is_some_and(|oid| oid != &spec.commit && CommitOid::parse(oid).is_ok()),
        Observation::Absent | Observation::Unavailable => spec.observed_oid.is_none(),
    };
    if bytes != record.canonical_bytes()
        || archived.as_deref() != Some(bytes.as_slice())
        || !valid_observation
        || spec.profile != PROFILE
        || spec.intent != id.as_str()
        || spec.source != intent.spec.source
        || spec.commit != intent.spec.commit
        || spec.tree != intent.spec.tree
        || spec.peer != intent.spec.peer
        || spec.destination != intent.spec.destination
        || spec.observation.code() != observation
        || (spec.content_checked
            && (spec.read_operation.is_none_or(|id| id <= 0)
                || spec.read_outcome.as_deref() != Some("succeeded")
                || spec.observation != Observation::Available
                || spec.observed_oid.as_deref() != Some(spec.commit.as_str())))
    {
        return Err(TransportError::Invalid(
            "forged or mismatched historical receipt".into(),
        ));
    }
    Ok(Some(Receipt {
        id: record.id(),
        spec,
    }))
}
