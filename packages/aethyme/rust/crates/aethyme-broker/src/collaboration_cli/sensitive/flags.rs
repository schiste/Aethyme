//! Flags and errors of the sensitive response commands.

use super::*;

pub(super) struct SensitiveFlags<'a>(pub(super) BTreeMap<&'a str, &'a str>);

impl<'a> SensitiveFlags<'a> {
    pub(super) fn parse(rest: &[&'a str], allowed: &[&str]) -> Result<Self, Failure> {
        if rest.len() > 32 || !rest.len().is_multiple_of(2) {
            return Err(Failure::usage("expected a finite set of flag/value pairs"));
        }
        let mut values = BTreeMap::new();
        for pair in rest.as_chunks::<2>().0 {
            let (flag, value) = (pair[0], pair[1]);
            if !allowed.contains(&flag)
                || value.trim().is_empty()
                || value.starts_with("--")
                || value.len() > 4096
                || value.contains('\0')
                || values.insert(flag, value).is_some()
            {
                return Err(Failure::usage("unknown, duplicate, or invalid flag value"));
            }
        }
        Ok(Self(values))
    }

    pub(super) fn one(&self, name: &str) -> Result<&'a str, Failure> {
        self.0
            .get(name)
            .copied()
            .ok_or_else(|| Failure::usage(format!("{name} is required")))
    }
}

pub(super) fn response_error(error: response::SensitiveError) -> Failure {
    let code = match &error {
        response::SensitiveError::Quarantined => "sensitive_response_quarantined",
        response::SensitiveError::Mismatch => "sensitive_request_mismatch",
        response::SensitiveError::NotFrozen => "authority_not_frozen",
        response::SensitiveError::Busy => "sensitive_work_active",
        response::SensitiveError::UnknownWork => "sensitive_work_unknown",
        response::SensitiveError::UnclassifiedFiles => "sensitive_residuals",
        response::SensitiveError::Io(_) => "io",
        response::SensitiveError::Sqlite(_) => "sqlite",
        response::SensitiveError::Json(_) => "invalid_sensitive_state",
        response::SensitiveError::State(_) => "state",
        response::SensitiveError::Authority(_) => "authority_unavailable",
        response::SensitiveError::Gc(_) => "archive_unavailable",
        response::SensitiveError::Invalid(_) => "invalid_sensitive_state",
    };
    Failure::domain(code, error.to_string())
}

pub(super) fn reason(value: &str) -> Result<ReasonCode, Failure> {
    match value {
        "suspected_test_secret_exposure" => Ok(ReasonCode::SuspectedTestSecretExposure),
        "misrouted_context" => Ok(ReasonCode::MisroutedContext),
        "operator_requested_purge" => Ok(ReasonCode::OperatorRequestedPurge),
        _ => Err(Failure::usage(
            "--reason must be a supported fixed reason code",
        )),
    }
}
