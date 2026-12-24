//! Loading revisions and their history.

use super::*;

/// Re-read the immutable record and verify its identity before using it.
pub fn load_revision(
    store: &CollaborationStore,
    id: &RecordId,
) -> Result<TargetRevision, TargetError> {
    let _response = crate::collaboration_sensitive::response_use(store)?;
    load_revision_under_response(store, id, &_response)
}

/// Revalidate selected D10 transitions against the approved project history
/// before the legacy composer can collapse equal capture lineages. A repeated
/// logical operation is considered once only when its full transition is
/// byte-for-byte equivalent; divergent transitions under one logical ID are
/// refused.
pub(crate) fn validate_d10_file_namespace(
    store: &CollaborationStore,
    pinned: &TargetRevision,
    selected: &[String],
) -> Result<(), TargetError> {
    let Some(bindings) = &pinned.revision_bindings else {
        return Ok(());
    };
    let loaded = revision::validate_bindings(store, &pinned.spec, bindings.clone())?;
    revision::validate_selected_transition_order(
        &pinned.spec,
        selected,
        &loaded.revisions,
        &loaded.identity_transitions,
    )
}

/// Read a revision while the caller already holds the response-use barrier.
/// This avoids reopening a content barrier underneath a higher-level guard.
pub(crate) fn load_revision_under_response(
    store: &CollaborationStore,
    id: &RecordId,
    response: &crate::collaboration_sensitive::ResponseUse,
) -> Result<TargetRevision, TargetError> {
    if !response.covers(store) {
        return Err(TargetError::Unauthorized);
    }
    crate::collaboration_sensitive::ensure_available(store)?;
    let (target, body, released): (String, Vec<u8>, bool) = store
        .read_connection()
        .query_row(
            "SELECT target, body, released FROM local_target_revisions WHERE revision = ?1",
            [id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or(TargetError::Missing)?;
    let record = Record::decode(&body, &[&TARGET_REVISION_SCHEMA])
        .map_err(|e| TargetError::Corrupt(e.to_string()))?;
    if record.id() != *id || record.canonical_bytes() != body {
        return Err(TargetError::Corrupt("revision digest".into()));
    }
    let json: serde_json::Value = serde_json::from_slice(&body)?;
    if json["target"].as_str() != Some(&target) {
        return Err(TargetError::Corrupt("revision target".into()));
    }
    let issuer = json["issuer"]
        .as_str()
        .ok_or_else(|| TargetError::Corrupt("issuer".into()))?
        .to_string();
    let spec: TargetSpec = serde_json::from_value(json["spec"].clone())?;
    let has_revision_bindings = json.get("revision_bindings").is_some();
    if released && has_revision_bindings {
        return Err(TargetError::Released);
    }
    if normalize_with_d10(spec.clone(), has_revision_bindings)? != spec {
        return Err(TargetError::Corrupt("unnormalized target".into()));
    }
    let revision_bindings = match json.get("revision_bindings") {
        None => None,
        Some(serde_json::Value::Null) => {
            return Err(TargetError::Corrupt("null D10 revision bindings".into()));
        }
        Some(value) => {
            let bindings: D10RevisionBindings = serde_json::from_value(value.clone())?;
            if bindings
                .revisions
                .windows(2)
                .any(|pair| pair[0].contribution >= pair[1].contribution)
            {
                return Err(TargetError::Corrupt(
                    "D10 contribution mappings are not strictly sorted".into(),
                ));
            }
            let loaded = revision::validate_bindings(store, &spec, bindings.clone())?;
            if loaded.bindings != bindings {
                return Err(TargetError::Corrupt(
                    "D10 contribution mappings are not sorted".into(),
                ));
            }
            Some(loaded.bindings)
        }
    };
    Ok(TargetRevision {
        id: id.clone(),
        target,
        issuer,
        spec,
        revision_bindings,
    })
}

/// Load the immutable body for historical display. Active revisions go
/// through the full D10 archive and identity-history validator. Released D10
/// revisions retain only their canonical local body; this view cannot be
/// passed to execution or target-selection APIs.
pub(crate) fn load_revision_history_under_response(
    store: &CollaborationStore,
    id: &RecordId,
    response: &crate::collaboration_sensitive::ResponseUse,
) -> Result<TargetRevisionHistory, TargetError> {
    if !response.covers(store) {
        return Err(TargetError::Unauthorized);
    }
    crate::collaboration_sensitive::ensure_available(store)?;
    let (target, body, released): (String, Vec<u8>, bool) = store
        .read_connection()
        .query_row(
            "SELECT target, body, released FROM local_target_revisions WHERE revision = ?1",
            [id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or(TargetError::Missing)?;
    let record = Record::decode(&body, &[&TARGET_REVISION_SCHEMA])
        .map_err(|error| TargetError::Corrupt(error.to_string()))?;
    if record.id() != *id || record.canonical_bytes() != body {
        return Err(TargetError::Corrupt("revision digest".into()));
    }
    let json: serde_json::Value = serde_json::from_slice(&body)?;
    if json["target"].as_str() != Some(&target) {
        return Err(TargetError::Corrupt("revision target".into()));
    }
    let issuer = json["issuer"]
        .as_str()
        .ok_or_else(|| TargetError::Corrupt("issuer".into()))?
        .to_string();
    let spec: TargetSpec = serde_json::from_value(json["spec"].clone())?;
    let has_revision_bindings = json.get("revision_bindings").is_some();
    if normalize_with_d10(spec.clone(), has_revision_bindings)? != spec {
        return Err(TargetError::Corrupt("unnormalized target".into()));
    }
    match json.get("revision_bindings") {
        None => {}
        Some(serde_json::Value::Null) => {
            return Err(TargetError::Corrupt("null D10 revision bindings".into()));
        }
        Some(value) => {
            let bindings: D10RevisionBindings = serde_json::from_value(value.clone())?;
            if bindings
                .revisions
                .windows(2)
                .any(|pair| pair[0].contribution >= pair[1].contribution)
            {
                return Err(TargetError::Corrupt(
                    "D10 contribution mappings are not strictly sorted".into(),
                ));
            }
        }
    }
    if !released {
        let active = load_revision_under_response(store, id, response)?;
        return Ok(TargetRevisionHistory {
            id: active.id,
            target: active.target,
            issuer: active.issuer,
            spec: active.spec,
        });
    }
    Ok(TargetRevisionHistory {
        id: id.clone(),
        target,
        issuer,
        spec,
    })
}
