//! Receipt counts come from successful hook output, never query timing.
//! These are observations of delivery, not claims that an agent used a citation.
use serde_json::{Value, json};

pub(super) fn summary(rows: &[Value]) -> Value {
    let mut samples = 0;
    let mut invalid = 0;
    let mut unchanged = 0;
    let mut missing = 0;
    let mut emitted = 0;
    let mut sent_bytes = 0;
    let mut selected_bytes = 0;
    let mut errors = 0;
    for row in rows {
        if !matches!(
            row["command"].as_str(),
            Some("hook.SessionStart" | "hook.UserPromptSubmit")
        ) {
            continue;
        }
        let Some(data) = row.get("knowledge_delivery") else {
            continue;
        };
        let Some((available, included)) = validate(data) else {
            invalid += 1;
            continue;
        };
        samples += 1;
        selected_bytes += available;
        if data["status"] != "verify_revision" {
            missing += 1;
        }
        if data["mode"] == "unchanged" {
            unchanged += 1;
        } else if row["hook_delivery"] != "context" {
            errors += 1;
        } else if included > 0 {
            emitted += 1;
            sent_bytes += included;
        }
    }
    if samples == 0 && invalid == 0 {
        return Value::Null;
    }
    json!({"samples":samples,"invalid":invalid,"unchanged":unchanged,
        "without_evidence":missing,"with_evidence_emitted":emitted,"output_unconfirmed":errors,
        "selected_bytes":selected_bytes,"emitted_bytes":sent_bytes})
}

fn validate(data: &Value) -> Option<(u64, u64)> {
    let available = data["selected_bytes"].as_u64()?;
    let included = data["included_bytes"].as_u64()?;
    let count = data["selected"].as_u64()?;
    let sent = data["included"].as_u64()?;
    if data["schema_version"] != 1
        || available > 3072
        || included > available
        || count > 3
        || sent > count
        || (sent == 0) != (included == 0)
        || (count == 0) != (available == 0)
        || !matches!(
            data["status"].as_str(),
            Some("verify_revision" | "missing" | "unavailable" | "branch_changed")
        )
        || (count > 0) != (data["status"] == "verify_revision")
        || !matches!(
            data["mode"].as_str(),
            Some("append" | "replace" | "unchanged")
        )
        || data["mode"] == "unchanged" && included != 0
        || data["mode"] == "replace" && (included != available || sent != count)
    {
        return None;
    }
    Some((available, included))
}

#[test]
fn distinguish_rendered_failed_and_suppressed_context() {
    let sent = json!({"command":"hook.SessionStart","hook_delivery":"context","knowledge_delivery":{
        "schema_version":1,"status":"verify_revision","mode":"replace","selected":1,"selected_bytes":12,
        "included":1,"included_bytes":12,"private":"secret"}});
    let mut error = sent.clone();
    error["hook_delivery"] = json!("output_error");
    let mut repeated = sent.clone();
    repeated["knowledge_delivery"]["mode"] = json!("unchanged");
    repeated["knowledge_delivery"]["included"] = json!(0);
    repeated["knowledge_delivery"]["included_bytes"] = json!(0);
    let mut invalid = sent.clone();
    invalid["knowledge_delivery"]["selected_bytes"] = json!(5000);
    let v = summary(&[sent, error, repeated, invalid]);
    assert_eq!(
        v,
        json!({"samples":3,"invalid":1,"unchanged":1,"without_evidence":0,"with_evidence_emitted":1,"output_unconfirmed":1,"selected_bytes":36,"emitted_bytes":12})
    );
    assert!(summary(&[json!({"command":"status"})]).is_null());
}
