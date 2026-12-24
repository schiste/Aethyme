use super::*;

/// Fields a client may not send on the by-name path: each is something the
/// hub resolves itself.
pub(super) const FORBIDDEN_FIELDS: [&str; 8] = [
    "argv",
    "cwd",
    "env",
    "key",
    "transport",
    "path",
    "auth",
    "entry",
];

/// A refusal: a stable code the client sees, and a detail for the hub log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub detail: String,
}

pub(super) fn refuse(code: &'static str, detail: impl Into<String>) -> Refusal {
    Refusal {
        code,
        detail: detail.into(),
    }
}
