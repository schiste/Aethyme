//! Adding facts to the payload of a close event.

use super::*;

/// `payload` with its `close_reason` replaced by `close_reason`.
pub(crate) fn with_close_reason(payload: &str, close_reason: &str) -> String {
    let mut value: Value =
        serde_json::from_str(payload).unwrap_or_else(|_| Value::Object(Default::default()));
    if let Value::Object(fields) = &mut value {
        fields.insert("close_reason".into(), json!(close_reason));
    }
    value.to_string()
}

/// `payload` with `work_class` set: what the abandonment window's per-class
/// gate found the session's work to be when it closed (`landed`,
/// `pushed_unmerged`, `unpushed`).
pub(crate) fn with_work_class(payload: &str, work_class: &str) -> String {
    let mut value: Value =
        serde_json::from_str(payload).unwrap_or_else(|_| Value::Object(Default::default()));
    if let Value::Object(fields) = &mut value {
        fields.insert("work_class".into(), json!(work_class));
    }
    value.to_string()
}

/// `payload` with `rescue` set: the remote ref that holds the session's
/// unpushed head, pushed and read back before the close.
pub(crate) fn with_rescue_ref(
    payload: &str,
    remote: &str,
    reference: &str,
    commit: &str,
) -> String {
    let mut value: Value =
        serde_json::from_str(payload).unwrap_or_else(|_| Value::Object(Default::default()));
    if let Value::Object(fields) = &mut value {
        fields.insert(
            "rescue".into(),
            json!({
                "remote": remote,
                "ref": reference,
                "commit": commit,
                "restore": format!("git fetch {remote} {reference}"),
            }),
        );
    }
    value.to_string()
}
