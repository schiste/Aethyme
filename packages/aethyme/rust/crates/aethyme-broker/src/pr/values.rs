//! Small readers of JSON values and paths.

use super::*;

pub(super) fn author_login(value: &Value) -> Option<String> {
    value
        .get("author")
        .and_then(|author| str_value(author, "login"))
        .map(str::to_string)
}

pub(super) fn str_value<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    value.get(field).and_then(serde_json::Value::as_str)
}

pub(super) fn i64_value(value: &Value, field: &str) -> Option<i64> {
    value.get(field).and_then(serde_json::Value::as_i64)
}

pub(super) fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
