//! Strict readers for the `{kind, …}` subject and profile objects.

use super::*;

/// Read a `{kind, …}` object with exactly the members its kind needs.
fn tagged<'a>(
    field: &str,
    value: Option<&'a Value>,
    kinds: &[(&str, &str)],
) -> Result<(&'a str, &'a str), AnalysisError> {
    let malformed = || AnalysisError::Malformed {
        field: field.to_string(),
    };
    let Some(Value::Object(object)) = value else {
        return Err(malformed());
    };
    let Some(Value::String(kind)) = object.get("kind") else {
        return Err(malformed());
    };
    let (_, key) = kinds
        .iter()
        .find(|(k, _)| k == kind)
        .ok_or_else(malformed)?;
    match object.get(key) {
        Some(Value::String(text)) if object.len() == 2 && !text.is_empty() => Ok((kind, text)),
        _ => Err(malformed()),
    }
}

pub(super) fn read_subject(field: &str, value: Option<&Value>) -> Result<Subject, AnalysisError> {
    let kinds = [
        ("source_snapshot", "id"),
        ("legacy_git_revision", "revision"),
        ("changed_paths", "digest"),
    ];
    match tagged(field, value, &kinds)? {
        ("source_snapshot", id) => {
            SourceSnapshotId::parse(id)
                .map(Subject::Snapshot)
                .map_err(|_| AnalysisError::Malformed {
                    field: field.to_string(),
                })
        }
        ("legacy_git_revision", revision) if is_git_object_id(revision) => {
            Ok(Subject::LegacyGitRevision(revision.to_string()))
        }
        ("changed_paths", digest) if digest.len() == 64 && is_git_object_id(digest) => {
            Ok(Subject::ChangedPaths(digest.to_string()))
        }
        _ => Err(AnalysisError::Malformed {
            field: field.to_string(),
        }),
    }
}

pub(super) fn read_profile(value: Option<&Value>) -> Result<ProfileRef, AnalysisError> {
    match tagged("profile", value, &[("pinned", "id"), ("legacy", "name")])? {
        ("pinned", id) => {
            RecordId::parse(id)
                .map(ProfileRef::Pinned)
                .map_err(|_| AnalysisError::Malformed {
                    field: "profile".into(),
                })
        }
        (_, name) => Ok(ProfileRef::Legacy(name.to_string())),
    }
}

/// A full lowercase SHA-1 or SHA-256 Git object id.
fn is_git_object_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64)
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
