//! The shape of a synthesized group record.

use super::*;

pub(super) fn validate_synthesized_group_shape(
    group: &Record,
    status: &ResolutionAttemptStatus,
    request: &ResolutionRequest,
) -> Result<(), ResolutionError> {
    let fail = |detail: &str| ResolutionError::RecordMismatch {
        record: status
            .result
            .as_ref()
            .map(|record| record.id.as_str().to_string())
            .unwrap_or_else(|| status.request.id.as_str().to_string()),
        detail: detail.into(),
    };
    let bytes = group.canonical_bytes();
    let payload: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|error| invalid(format!("synthesized group JSON: {error}")))?;
    let object = payload
        .as_object()
        .ok_or_else(|| fail("synthesized group is not an object"))?;
    let allowed = [
        "schema",
        "request",
        "decision",
        "constituents",
        "contents",
        "derived_from",
        "resolver",
        "brief",
        "attempt",
        "baseline",
        "accumulator",
        "candidate",
        "candidate_commit",
        "profile",
        "requires_verification",
    ];
    if object.keys().any(|key| !allowed.contains(&key.as_str()))
        || payload["schema"].as_str() != Some(SYNTHESIZED_GROUP_SCHEMA_NAME)
        || group.get("request") != Some(&text(status.request.id.as_str()))
        || group.get("decision") != Some(&text(&request.decision.key()))
        || group.get("attempt") != Some(&Value::Integer(i64::from(status.attempt)))
        || group.get("baseline") != Some(&text(request.baseline.snapshot_id.as_str()))
        || group.get("accumulator") != Some(&text(request.accumulator.snapshot_id.as_str()))
        || group.get("profile") != Some(&text(SYNTHESIS_PROFILE))
        || group.get("requires_verification") != Some(&Value::Bool(true))
    {
        return Err(fail("synthesized group bindings or schema fields changed"));
    }

    let constituents = Value::Array(request.members.iter().map(member_value).collect());
    let mut contents: Vec<&GroupMember> = request.contents.iter().collect();
    for member in &request.members {
        if !contents
            .iter()
            .any(|existing| existing.lineage == member.lineage)
        {
            contents.push(member);
        }
    }
    let expected_contents =
        Value::Array(contents.iter().map(|member| member_value(member)).collect());
    let derived_from = Value::Array(contents.iter().map(|member| text(&member.id)).collect());
    if group.get("constituents") != Some(&constituents)
        || group.get("contents") != Some(&expected_contents)
        || group.get("derived_from") != Some(&derived_from)
    {
        return Err(fail(
            "synthesized group contributions differ from its request",
        ));
    }

    match group.get("resolver") {
        Some(Value::Object(resolver))
            if resolver.len() == 2
                && ["name", "version"].iter().all(|key| {
                    matches!(resolver.get(key), Some(Value::String(value))
                        if !value.trim().is_empty()
                            && value.len() <= 256
                            && !value.bytes().any(|byte| byte.is_ascii_control()))
                }) => {}
        _ => return Err(fail("synthesized group resolver identity is malformed")),
    }
    if let Some(brief) = group.get("brief")
        && !matches!(brief, Value::String(_))
    {
        return Err(fail("synthesized group brief is malformed"));
    }
    Ok(())
}
