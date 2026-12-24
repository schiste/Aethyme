//! What a credential line does.

use super::*;

pub(in crate::surface_flow) fn looks_like_credential_validation(lower: &str) -> bool {
    contains_any(
        lower,
        &[
            "authenticate",
            "authorize",
            "permission",
            "require_scope",
            "scope",
            "validate",
            "verify",
        ],
    )
}

pub(in crate::surface_flow) fn looks_like_credential_issue(lower: &str) -> bool {
    contains_any(
        lower,
        &[
            "issue",
            "mint",
            "generate",
            "create",
            "sign",
            "jwt.encode",
            "encode_jwt",
            "new_api_key",
        ],
    )
}

pub(in crate::surface_flow) fn looks_like_credential_store(lower: &str) -> bool {
    contains_any(
        lower,
        &[
            "store",
            "save",
            "persist",
            "set_cookie",
            "cookies.set",
            "session[",
            "localstorage.setitem",
            "securestorage",
        ],
    )
}

fn contains_any(value: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| value.contains(needle))
}
