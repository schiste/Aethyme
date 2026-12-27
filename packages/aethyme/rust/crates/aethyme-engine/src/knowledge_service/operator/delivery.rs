//! Receipt counts come from written output, never query timing.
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
    let mut moments = json!({"start":0,"touch":0,"refusal":0,"recheck":0});
    for row in rows {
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
        // A hook reports its own output. A command records what it wrote.
        let written = row["hook_delivery"] == "context" || data["written"] == true;
        if data["mode"] == "unchanged" {
            unchanged += 1;
        } else if !written {
            errors += 1;
        } else if included > 0 {
            emitted += 1;
            sent_bytes += included;
            // Rows from before the moments existed name none.
            let moment = data["moment"].as_str().unwrap_or_default();
            if let Some(count) = moments[moment].as_u64() {
                moments[moment] = json!(count + 1);
            }
        }
    }
    if samples == 0 && invalid == 0 {
        return Value::Null;
    }
    json!({"samples":samples,"invalid":invalid,"unchanged":unchanged,
        "without_evidence":missing,"with_evidence_emitted":emitted,"output_unconfirmed":errors,
        "selected_bytes":selected_bytes,"emitted_bytes":sent_bytes,
        "emitted_by_moment":moments})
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
    let mut refusal = sent.clone();
    refusal["command"] = json!("submit");
    refusal["hook_delivery"] = Value::Null;
    refusal["knowledge_delivery"]["moment"] = json!("refusal");
    refusal["knowledge_delivery"]["written"] = json!(true);
    let v = summary(&[sent, error, repeated, invalid, refusal]);
    assert_eq!(
        v,
        json!({"samples":4,"invalid":1,"unchanged":1,"without_evidence":0,"with_evidence_emitted":2,"output_unconfirmed":1,"selected_bytes":48,"emitted_bytes":24,
            "emitted_by_moment":{"start":0,"touch":0,"refusal":1,"recheck":0}})
    );
    assert!(summary(&[json!({"command":"status"})]).is_null());
}
