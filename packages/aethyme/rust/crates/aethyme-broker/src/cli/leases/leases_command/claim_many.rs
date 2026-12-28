//! Several claims: every result is reported.

use super::*;

pub(super) fn claim_many(
    parsed: &Parsed,
    broker: &mut crate::Broker,
    session: i64,
    session_info: &crate::Session,
    paths: &[String],
) -> Result<(), UsageError> {
    // Claims are independent: report every result and return a failure
    // if any path could not be claimed. Never imply atomicity.
    let mut results = Vec::with_capacity(paths.len());
    let mut failures = 0usize;
    let mut failure_reasons = Vec::new();
    for path in paths {
        let is_directory = std::path::Path::new(&session_info.worktree_path)
            .join(path)
            .is_dir();
        let scope_warning = crate::leases::exact_directory_claim_warning(path, is_directory);
        match broker.claim_lease(session, path, parsed.ttl_seconds.map(|s| s * 1000)) {
            Ok(report) => results.push(serde_json::json!({
                "requested_path": path,
                "report": report,
                "scope_warning": scope_warning,
            })),
            Err(error) => {
                failures += 1;
                failure_reasons.push(format!("{path}: {error}"));
                results.push(serde_json::json!({
                    "requested_path": path,
                    "error": error.to_string(),
                }));
            }
        }
    }
    let claimed = results
        .iter()
        .filter_map(|claim| Some(claim["report"]["path"].as_str()?.to_owned()))
        .collect::<Vec<_>>();
    let mut result = serde_json::json!({
        "session_id": session,
        "atomic": false,
        "failures": failures,
        "claims": results,
    });
    if let Some(text) = crate::agent_hook::knowledge::touch::claim(broker, session, &claimed) {
        result["knowledge_context"] = serde_json::json!({"untrusted": true, "text": text});
    }
    out!("{}", serde_json::to_string_pretty(&result)?);
    if failures > 0 {
        return Err(UsageError::Message(format!(
            "{failures} lease claim(s) failed: {}",
            failure_reasons.join("; ")
        )));
    }
    Ok(())
}
