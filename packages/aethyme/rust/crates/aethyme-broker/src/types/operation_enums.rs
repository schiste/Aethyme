//! Stored strings for coordinated operations.

use super::*;

text_enum!(OperationProvider, "coordinated_operations.provider", {
    Git => "git",
    Github => "github",
});

text_enum!(OperationEffect, "coordinated_operations.effect", {
    Read => "read",
    Write => "write",
    Destructive => "destructive",
});

text_enum!(OperationStatus, "coordinated_operations.status", {
    Prepared => "prepared",
    Running => "running",
    Succeeded => "succeeded",
    Failed => "failed",
    OutcomeUnknown => "outcome_unknown",
    ReconciledSucceeded => "reconciled_succeeded",
    ReconciledFailed => "reconciled_failed",
});

text_enum!(OperationIdentityProvenance, "coordinated_operations.identity_provenance", {
    LegacyUnverifiedIdentity => "legacy_unverified_identity",
    VerifiedCanonical => "verified_canonical",
    LocalRepository => "local_repository",
});
