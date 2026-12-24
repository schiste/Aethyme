//! Stating the size of the output inside the output.

use super::*;

pub(super) fn opt(rest: &[String], flag: &str) -> Option<String> {
    rest.windows(2)
        .find(|pair| pair[0] == flag)
        .map(|pair| pair[1].clone())
}

pub(super) fn jstr(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".to_string())
}
