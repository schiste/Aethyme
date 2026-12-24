//! `collaboration capture` recover, abort, receipt and release.

use super::*;

pub(super) fn capture_recover(main_root: &Path) -> Result<Output, Failure> {
    let mut store = open(main_root)?;
    let report =
        recover(&mut store).map_err(|error| Failure::domain(error.code(), error.to_string()))?;
    let recovered: Vec<Value> = report
        .recovered
        .iter()
        .map(|r| json!({ "operation_id": r.operation_id.as_str(), "from": r.from, "to": r.to }))
        .collect();
    let errors: Vec<Value> = report
        .errors
        .iter()
        .map(|(id, error)| {
            json!({ "operation_id": id.as_str(), "code": error.code(), "message": error.to_string() })
        })
        .collect();
    let mut text = format!(
        "recovered {} capture(s); {} could not be resolved\n",
        recovered.len(),
        errors.len()
    );
    for r in &report.recovered {
        text.push_str(&format!(
            "  {} {} -> {}\n",
            r.operation_id.as_str(),
            r.from,
            r.to
        ));
    }
    for (id, error) in &report.errors {
        text.push_str(&format!("  {} {}: {error}\n", id.as_str(), error.code()));
    }
    Ok((
        json!({ "schema": CAPTURE_RECOVER_SCHEMA, "recovered": recovered, "errors": errors }),
        text,
    ))
}

pub(super) fn capture_abort(main_root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let operation_id = operation(rest)?;
    let mut store = open(main_root)?;
    abort(&mut store, &operation_id)
        .map_err(|error| Failure::domain(error.code(), error.to_string()))?;
    Ok((
        json!({ "schema": CAPTURE_ABORT_SCHEMA, "operation_id": operation_id.as_str(), "aborted": true }),
        format!("aborted {}\n", operation_id.as_str()),
    ))
}

pub(super) fn capture_receipt(main_root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let operation_id = operation(rest)?;
    let mut store = open(main_root)?;
    let found = receipt(&mut store, &operation_id)
        .map_err(|error| Failure::domain(error.code(), error.to_string()))?;
    let Some(receipt) = found else {
        return Err(Failure::refused(
            "no_receipt",
            format!("{} has no committed receipt", operation_id.as_str()),
            "run `aethyme collab status` to see its state",
        ));
    };
    let value = json!({
        "schema": CAPTURE_RECEIPT_SCHEMA,
        "operation_id": receipt.operation_id.as_str(),
        "status": receipt.status,
        "durability": receipt.durability,
        "contribution": receipt.contribution.as_str(),
        "base": receipt.base.as_str(),
        "result": receipt.result.as_str(),
        "retention": receipt.retention.describe(),
        "receipt_record_id": receipt.receipt_record_id.as_str(),
    });
    let text = format!(
        "{} {} ({})\n  contribution {}\n  base {}\n  result {}\n  retention {}\n",
        receipt.operation_id.as_str(),
        receipt.status,
        receipt.durability,
        receipt.contribution.as_str(),
        receipt.base.as_str(),
        receipt.result.as_str(),
        receipt.retention.describe()
    );
    Ok((value, text))
}

pub(super) fn with_schema(schema: &str, value: impl serde::Serialize) -> Value {
    let mut value = serde_json::to_value(value).unwrap_or(Value::Null);
    if let Value::Object(map) = &mut value {
        map.insert("schema".into(), json!(schema));
    }
    value
}
