//! Checking a conflict wave still links to its records.

use super::*;

pub(super) fn parse_sha256_object_digest(value: &str) -> Result<ObjectDigest, ComposeError> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(ComposeError::InvalidRequest(
            "synthesized artifact digest is not canonical SHA-256".into(),
        ));
    }
    let mut bytes = [0; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        let offset = index * 2;
        *byte = u8::from_str_radix(&value[offset..offset + 2], 16).map_err(|_| {
            ComposeError::InvalidRequest("synthesized artifact digest is malformed".into())
        })?;
    }
    Ok(ObjectDigest::from_bytes(bytes))
}

pub(super) fn validate_current_conflict_wave_links(
    wave: &crate::local_wave::Wave,
    wave_id: &RecordId,
    owner: &crate::local_target::ControllerOwner,
    binding: &crate::local_wave::CurrentConflictRequestBinding,
) -> Result<(), &'static str> {
    if wave.id != *wave_id
        || wave.phase != crate::local_wave::WavePhase::Blocked
        || wave.spec.target != owner.target()
        || wave.spec.issuer != owner.issuer()
        || wave.spec.prior_completion.is_some()
        || wave.spec.selected != binding.plan_payload.selected
        || wave.resolution_request.as_ref() != Some(&binding.request)
        || wave.composition_source.as_ref() != Some(&binding.source)
        || wave.resolution_result.is_some()
        || wave.candidate_snapshot.is_some()
        || wave.candidate_commit.is_some()
        || wave.recipe_object.is_some()
    {
        return Err(
            "synthesized request and frozen source are not linked to this current blocked wave",
        );
    }
    Ok(())
}

pub(super) fn validate_current_blocked_conflict_wave(
    wave: &crate::local_wave::Wave,
    expected_version: i64,
    status: &crate::local_target::ControllerStatus,
    latest_sequence: i64,
    released: bool,
    binding: &crate::local_wave::CurrentConflictRequestBinding,
) -> Result<(), &'static str> {
    let revision_matches = status
        .revision
        .as_ref()
        .is_some_and(|revision| revision.as_str() == wave.spec.revision);
    let idle_target =
        status.phase == crate::local_target::Phase::Idle && status.resume_phase.is_none();
    if status.version != expected_version
        || !revision_matches
        || !idle_target
        || latest_sequence != wave.spec.sequence
        || released
    {
        return Err("conflict request is no longer current on the blocked wave");
    }
    if wave.spec.selected != binding.plan_payload.selected {
        return Err("frozen conflict plan differs from the current blocked wave");
    }
    Ok(())
}

pub(super) fn validate_current_conflict_result(
    wave: &crate::local_wave::Wave,
    binding: &crate::local_wave::CurrentConflictRequestBinding,
    result: &crate::resolution::RecordRef,
    synthesis: &crate::resolution::UnverifiedSynthesis,
    request: &CompositionRequest,
) -> Result<(), &'static str> {
    if synthesis.request.record() != &binding.request
        || synthesis.status.request != binding.request
        || synthesis.group_record != *result
        || synthesis.status.result.as_ref() != Some(result)
        || synthesis.candidate.baseline != request.baseline
        || synthesis.request.baseline().commit != request.baseline
        || synthesis.request.baseline().snapshot_id.as_str() != wave.spec.baseline
        || synthesis.candidate.producer
            != (Producer::Resolver {
                profile: crate::resolution::SYNTHESIS_PROFILE.into(),
            })
        || synthesis.candidate.mode != CompositionMode::Synthesized
        || synthesis.candidate.baseline_source != COMPOSER_BASELINE_SOURCE
    {
        return Err("settled resolver result differs from the exact frozen conflict request");
    }
    Ok(())
}
