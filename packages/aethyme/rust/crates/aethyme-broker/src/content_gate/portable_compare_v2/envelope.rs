//! Closed objects, verdicts and envelopes.

use super::*;

pub(super) fn closed(v: &Value, allowed: &[&str]) -> Result<(), &'static str> {
    if v.as_object()
        .ok_or("expected object")?
        .keys()
        .any(|k| !allowed.contains(&k.as_str()))
    {
        return Err("unsupported verdict field");
    }
    Ok(())
}

fn valid_sha(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

pub(super) fn closed_verdict(v: &Value) -> Result<(), &'static str> {
    closed(
        v,
        &[
            "schema",
            "status",
            "subject",
            "validator",
            "evaluated_at",
            "reason",
            "summary",
            "checks",
            "findings",
            "findings_omitted",
            "extensions",
        ],
    )?;
    closed(&v["subject"], &["change_id", "base", "entries"])?;
    closed(&v["subject"]["base"], &["kind", "revision"])?;
    for entry in v["subject"]["entries"]
        .as_array()
        .ok_or("invalid subject")?
    {
        closed(entry, &["entity_id", "sha256"])?;
    }
    closed(
        &v["validator"],
        &["name", "version", "profile", "profile_sha256"],
    )?;
    closed(
        &v["summary"],
        &[
            "checks",
            "passed",
            "failed",
            "not_checked",
            "blocking_failed",
            "blocking_not_checked",
        ],
    )?;
    for check in v["checks"].as_array().ok_or("invalid checks")? {
        closed(check, &["id", "status", "blocking", "reason"])?;
    }
    for finding in v["findings"].as_array().ok_or("invalid findings")? {
        closed(
            finding,
            &[
                "rule_id",
                "severity",
                "message",
                "entity_id",
                "check_id",
                "location",
                "subject",
                "suggestion",
            ],
        )?;
        if let Some(location) = finding.get("location") {
            closed(location, &["line", "column"])?;
        }
    }
    if let Some(ext) = v.get("extensions") {
        closed(
            ext,
            &[
                "aexeo.offline-input-binding.v1",
                "aexeo.observed-link-binding.v1",
                "aexeo.change-evidence-input-binding.v1",
                "aexeo.html-content-scope.v1",
            ],
        )?;
        let offline = ext.get("aexeo.offline-input-binding.v1");
        let observed = ext.get("aexeo.observed-link-binding.v1");
        let evidence = ext.get("aexeo.change-evidence-input-binding.v1");
        let valid_evidence = evidence.and_then(Value::as_str).is_some_and(valid_sha);
        let valid_offline = offline.and_then(Value::as_str).is_some_and(valid_sha);
        let valid_observed = observed.is_some_and(|value| {
            closed(value, &["inputs_sha256", "observations_sha256"]).is_ok()
                && value.as_object().is_some_and(|m| m.len() == 2)
                && ["inputs_sha256", "observations_sha256"]
                    .iter()
                    .all(|key| value[*key].as_str().is_some_and(valid_sha))
        });
        if (valid_offline as u8 + (valid_observed || valid_evidence) as u8) != 1
            || evidence.is_some() != valid_evidence
            || offline.is_some() != valid_offline
            || observed.is_some() != valid_observed
            || ext
                .get("aexeo.html-content-scope.v1")
                .is_some_and(|scope| scope.as_str() != Some("main"))
        {
            return Err("unsupported verdict extension");
        }
    }
    Ok(())
}

pub(super) fn envelope(bytes: &[u8]) -> Result<Value, &'static str> {
    if bytes.len() > MAX_ENVELOPE_BYTES {
        return Err("envelope exceeds size limit");
    }
    let value = parse_unique(bytes)?;
    closed(
        &value,
        &["schema", "binding_profile", "binding_sha256", "verdict"],
    )?;
    if value["schema"] != "content-gate.bound-verdict/v2"
        || value["binding_profile"] != "content-gate.candidate-binding/v1"
        || !value["binding_sha256"].as_str().is_some_and(valid_sha)
    {
        return Err("unsupported envelope or binding");
    }
    closed_verdict(&value["verdict"])?;
    Ok(value)
}
