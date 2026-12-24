use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Request,
    Notification,
    Response,
    Invalid,
}

/// What a message is, by its `method` and `id`.
pub fn kind(message: &Value) -> Kind {
    let has_method = message.get("method").and_then(Value::as_str).is_some();
    let has_id = message.get("id").is_some_and(|id| !id.is_null());
    match (has_method, has_id) {
        (true, true) => Kind::Request,
        (true, false) => Kind::Notification,
        (false, true) => Kind::Response,
        (false, false) => Kind::Invalid,
    }
}

/// A JSON-RPC error response.
pub fn error_response(id: Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut error = json!({"code": code, "message": message});
    if let Some(data) = data {
        error["data"] = data;
    }
    json!({"jsonrpc": "2.0", "id": id, "error": error})
}

/// The error code a hub uses for a request that may simply be retried.
pub const RETRYABLE: i64 = -32000;

/// A retryable error: the request was not answered and was not replayed.
pub fn retryable_error(id: Value, reason: &str) -> Value {
    error_response(id, RETRYABLE, reason, Some(json!({"retryable": true})))
}
