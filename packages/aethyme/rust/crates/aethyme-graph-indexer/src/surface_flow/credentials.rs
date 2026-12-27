//! Credential lifecycle lines.

use super::*;

mod shapes;

pub(in crate::surface_flow) use shapes::looks_like_credential_issue;
pub(in crate::surface_flow) use shapes::looks_like_credential_store;
pub(in crate::surface_flow) use shapes::looks_like_credential_validation;

pub(in crate::surface_flow) fn extract_credential_lifecycle_line(
    builder: &mut SurfaceBuilder<'_>,
    trimmed: &str,
    lower: &str,
    line_no: u32,
    runtime: &str,
) -> Result<(), LanguageIndexError> {
    if !contains_credential_term(lower) {
        return Ok(());
    }
    if looks_like_credential_validation(lower) {
        builder.push(
            NodeKind::CredentialOperation,
            EdgeAttributes::ValidatesCredential,
            &credential_lifecycle_name("validate", trimmed),
            "Credential validation operation",
            line_no,
            &[("runtime", runtime.to_string())],
        )?;
    }
    if looks_like_credential_issue(lower) {
        builder.push(
            NodeKind::CredentialOperation,
            EdgeAttributes::IssuesCredential,
            &credential_lifecycle_name("issue", trimmed),
            "Credential issue operation",
            line_no,
            &[("runtime", runtime.to_string())],
        )?;
    }
    if looks_like_credential_store(lower) {
        builder.push(
            NodeKind::CredentialOperation,
            EdgeAttributes::StoresCredential,
            &credential_lifecycle_name("store", trimmed),
            "Credential store operation",
            line_no,
            &[("runtime", runtime.to_string())],
        )?;
    }
    Ok(())
}

pub(in crate::surface_flow) fn is_auth_decorator(lower: &str) -> bool {
    lower.contains("login_required")
        || lower.contains("permission_required")
        || lower.contains("authentication_classes")
        || lower.contains("permission_classes")
        || lower.contains("require_scope")
        || lower.contains("csrf")
        || lower.contains("api_view")
}

pub(in crate::surface_flow) fn contains_credential_term(lower: &str) -> bool {
    lower.contains("authorization")
        || lower.contains("bearer")
        || lower.contains("token")
        || lower.contains("api_key")
        || lower.contains("apikey")
        || lower.contains("jwt")
        || lower.contains("jws")
        || lower.contains("oidc")
        || lower.contains("cookie")
        || lower.contains("credential")
        || lower.contains("secret")
}

fn credential_lifecycle_name(action: &str, line: &str) -> String {
    if let Some(value) = first_quoted_value(line) {
        format!("{action}:{value}")
    } else {
        format!("{action}:{}", compact_name(line))
    }
}
