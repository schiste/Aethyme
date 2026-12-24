//! Checking a revision against its project binding.

use super::*;

/// Resolve a revision packet against the locally approved project descriptor
/// and exact retained identity history. The packet stays advisory; this only
/// verifies that its immutable references and source transition are bound to
/// the selected project. Successful revision and brief bytes are returned for
/// the caller to retain alongside the peer event.
pub(super) fn validate_revision_project_binding(
    store: &mut CollaborationStore,
    packet: &Metadata,
) -> Result<Option<VerifiedRevisionRetention>, ExchangeError> {
    let Metadata::RevisionContribution {
        project_id,
        descriptor_record_id,
        descriptor_object_sha256,
        logical_contribution_id,
        capture_record_id,
        revision_record_id,
        revision_object_sha256,
        revision_bytes_hex,
        brief_object_sha256,
        brief_bytes_hex,
        scope,
        ..
    } = packet
    else {
        return Ok(None);
    };

    let project_id =
        ProjectId::parse(project_id).map_err(|_| invalid("revision project identity"))?;
    let descriptor_record_id = RecordId::parse(descriptor_record_id)
        .map_err(|_| invalid("revision descriptor identity"))?;
    let descriptor_object = archive::parse_digest(descriptor_object_sha256)
        .ok_or_else(|| invalid("revision descriptor object"))?;
    let logical_id = ContributionId::parse(logical_contribution_id)
        .map_err(|_| invalid("revision logical contribution identity"))?;
    let capture_record_id =
        RecordId::parse(capture_record_id).map_err(|_| invalid("revision capture lineage"))?;
    let revision_record_id =
        RecordId::parse(revision_record_id).map_err(|_| invalid("revision record identity"))?;
    let revision_object = archive::parse_digest(revision_object_sha256)
        .ok_or_else(|| invalid("revision object digest"))?;
    let revision_bytes = revision_bytes_hex.decode(MAX_REVISION_OBJECT_BYTES_IN_PACKET)?;
    let (revision, observed_revision_id) = ContributionRevision::from_record(&revision_bytes)
        .map_err(|_| invalid("revision record"))?;
    if observed_revision_id != revision_record_id
        || revision.project_id() != &project_id
        || revision.contribution_id() != &logical_id
        || revision.capture_record_id() != &capture_record_id
    {
        return Err(invalid("revision record binding"));
    }

    let approved = crate::collaboration_identity_store::resolve_approved_project_binding(store)
        .map_err(|_| invalid("approved project binding unavailable"))?
        .ok_or_else(|| invalid("approved project binding unavailable"))?;
    if approved.project_id() != &project_id
        || approved.descriptor_record_id() != &descriptor_record_id
        || approved.descriptor_object() != descriptor_object
    {
        return Err(invalid("revision is outside the approved project binding"));
    }
    let base_state = match crate::collaboration_identity_store::resolve_project_file_identity_state(
        store,
        &approved,
        revision.base(),
    )
    .map_err(|_| invalid("revision base identity state unavailable"))?
    {
        crate::collaboration_identity_store::IdentityStateResolution::Anchor(state)
        | crate::collaboration_identity_store::IdentityStateResolution::Bootstrap(state)
        | crate::collaboration_identity_store::IdentityStateResolution::Replayed(state) => state,
        crate::collaboration_identity_store::IdentityStateResolution::Unknown { .. } => {
            return Err(invalid("revision base identity state is unknown"));
        }
    };
    let brief_bytes = brief_bytes_hex
        .as_deref()
        .map(|encoded| {
            decode_lower_hex(
                encoded,
                aethyme_contracts::experimental_v0::brief::MAX_BRIEF_RECORD_BYTES,
            )
        })
        .transpose()?;
    let resolved = crate::collaboration_identity_store::validate_bound_contribution_revision_bytes(
        store,
        &approved,
        &base_state,
        &revision_record_id,
        revision_object,
        &logical_id,
        None,
        &revision_bytes,
        brief_bytes.as_deref(),
    )
    .map_err(|_| invalid("revision identity transition is not verified"))?;
    if resolved.record_id() != &revision_record_id
        || resolved.object_digest() != revision_object
        || resolved.revision() != &revision
        || resolved.capture_lineage() != &capture_record_id
        || resolved.base_state().snapshot_id() != revision.base()
        || resolved.result_state().snapshot_id() != revision.result()
    {
        return Err(invalid("revision identity transition binding"));
    }
    let mut actual_paths = BTreeSet::new();
    for state in resolved
        .identity_transition()
        .changes()
        .iter()
        .flat_map(|change| [change.before.as_ref(), change.after.as_ref()])
        .flatten()
    {
        let path = std::str::from_utf8(&state.path)
            .map_err(|_| invalid("revision scope contains a non-UTF-8 source path"))?;
        actual_paths.insert(path.to_string());
    }
    let actual_paths: Vec<_> = actual_paths.into_iter().collect();
    super::super::revision_paths(&actual_paths)?;
    if actual_paths.iter().collect::<BTreeSet<_>>() != scope.iter().collect::<BTreeSet<_>>() {
        return Err(invalid(
            "revision scope does not match verified source paths",
        ));
    }
    let brief_digest = match (brief_object_sha256, resolved.brief_digest()) {
        (Some(encoded), Some(digest)) if archive::parse_digest(encoded) == Some(digest) => {
            Some(digest)
        }
        (None, None) => None,
        _ => return Err(invalid("revision brief object binding")),
    };

    let retained_revision = archive::put_object(store, &revision_bytes)?;
    if retained_revision != revision_object {
        return Err(invalid("revision object changed during retention"));
    }
    let resolver_proof_objects = resolved.identity_proof_object_digests().clone();
    let mut retained = resolver_proof_objects.clone();
    retained.insert(descriptor_object);
    retained.insert(revision_object);
    if let Some(bytes) = brief_bytes.as_deref() {
        let digest = archive::put_object(store, bytes)?;
        if Some(digest) != brief_digest {
            return Err(invalid("revision brief digest changed during retention"));
        }
        retained.insert(digest);
    }
    if retained.len() > MAX_REVISION_PROOF_OBJECTS {
        return Err(ExchangeError::Limit);
    }
    let mut object_bytes = 0usize;
    let mut source_snapshots = BTreeSet::new();
    let mut proof_revision_ids = BTreeSet::new();
    for digest in &retained {
        let bytes = if *digest == revision_object {
            revision_bytes.as_slice()
        } else if Some(*digest) == brief_digest {
            brief_bytes
                .as_deref()
                .ok_or_else(|| invalid("revision brief bytes are absent"))?
        } else {
            // The resolver already verified these immutable objects. Read
            // them once more under the archive barrier to retain every
            // ancestor revision's base/result snapshots with the event.
            // A digest in this set must decode as either a revision or Brief.
            let object_limit = if *digest == descriptor_object {
                aethyme_contracts::experimental_v0::project_identity::MAX_DESCRIPTOR_BYTES
            } else {
                MAX_REVISION_PACKET_BYTES
            };
            let owned = archive::read_object_bounded(store, digest, object_limit)?;
            if resolver_proof_objects.contains(digest) {
                if let Ok((proof_revision, proof_id)) = ContributionRevision::from_record(&owned) {
                    proof_revision_ids.insert(proof_id);
                    source_snapshots.insert(proof_revision.base().clone());
                    source_snapshots.insert(proof_revision.result().clone());
                } else if Brief::from_record(&owned).is_err() {
                    return Err(invalid(
                        "revision proof object is not a canonical revision or brief",
                    ));
                }
            }
            object_bytes = object_bytes
                .checked_add(owned.len())
                .ok_or(ExchangeError::Limit)?;
            if object_bytes > MAX_REVISION_PROOF_BYTES {
                return Err(ExchangeError::Limit);
            }
            continue;
        };
        object_bytes = object_bytes
            .checked_add(bytes.len())
            .ok_or(ExchangeError::Limit)?;
        if object_bytes > MAX_REVISION_PROOF_BYTES {
            return Err(ExchangeError::Limit);
        }
        if *digest == revision_object || resolver_proof_objects.contains(digest) {
            if let Ok((proof_revision, proof_id)) = ContributionRevision::from_record(bytes) {
                proof_revision_ids.insert(proof_id);
                source_snapshots.insert(proof_revision.base().clone());
                source_snapshots.insert(proof_revision.result().clone());
            } else if resolver_proof_objects.contains(digest) && Brief::from_record(bytes).is_err()
            {
                return Err(invalid(
                    "revision proof object is not a canonical revision or brief",
                ));
            }
        }
    }
    if proof_revision_ids != *resolved.identity_proof_revision_ids()
        || source_snapshots.is_empty()
        || source_snapshots.len() > MAX_REVISION_PROOF_SNAPSHOTS
    {
        return Err(invalid("revision proof closure is incomplete or too large"));
    }
    Ok(Some(VerifiedRevisionRetention {
        object_digests: retained,
        source_snapshots,
        object_bytes,
    }))
}
