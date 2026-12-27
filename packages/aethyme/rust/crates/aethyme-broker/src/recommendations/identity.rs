//! Evidence, safe labels and stable identities.

use super::*;

pub(super) fn evidence(kind: &str, summary: &str) -> AdvisoryEvidence {
    AdvisoryEvidence {
        kind: kind.into(),
        summary: summary.into(),
    }
}

pub(super) fn safe_label(label: &str) -> String {
    let lower = label.to_ascii_lowercase();
    if label.is_empty()
        || label.len() > 128
        || label.chars().any(char::is_control)
        || ["secret", "token", "password", "credential"]
            .iter()
            .any(|needle| lower.contains(needle))
    {
        "redacted-gate".into()
    } else {
        label.to_owned()
    }
}

pub(crate) fn repository_relative(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4_096
        && !path.contains('\0')
        && Path::new(path)
            .components()
            .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
}

pub(crate) fn stable_identity(kind: RecommendationKind, scope: &str) -> String {
    let digest = format!("{:x}", Sha256::digest(scope.as_bytes()));
    format!("history:{}:{}", kind.as_str(), &digest[..24])
}
