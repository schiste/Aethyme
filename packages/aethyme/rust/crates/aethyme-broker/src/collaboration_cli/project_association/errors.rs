//! Association failures.

use super::*;

pub(super) fn identity_binding_failure(error: identity_store::IdentityStoreError) -> Failure {
    let code = error.code();
    let message = error.to_string();
    if matches!(error, identity_store::IdentityStoreError::Corrupt(_)) {
        Failure::refused(
            code,
            message,
            "repair or restore the local project identity record before associating clones",
        )
    } else {
        Failure::domain(code, message)
    }
}

pub(super) fn sqlite(error: rusqlite::Error) -> Failure {
    Failure::domain("sqlite", error.to_string())
}
