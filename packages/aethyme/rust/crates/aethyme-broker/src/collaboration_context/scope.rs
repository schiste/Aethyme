//! Dependency keys and envelope scope.

use super::*;

/// The posting keys a query depends on: a contribution that could match
/// any reason posts under at least one of them. Scope refs are at most
/// [`MAX_SCOPE_REF_BYTES`], so only ancestors that short can match one.
pub(super) fn dependency_keys(
    scope: &[Vec<u8>],
    related: &[(Vec<u8>, String)],
) -> BTreeSet<Vec<u8>> {
    let mut keys = BTreeSet::new();
    for path in scope {
        keys.insert(posting(TAG_PATH, path));
        let directory = parent(path);
        if !directory.is_empty() {
            keys.insert(posting(TAG_DIRECTORY, directory));
        }
        let mut prefix = path.as_slice();
        loop {
            if prefix.len() <= MAX_SCOPE_REF_BYTES {
                keys.insert(posting(TAG_REF, prefix));
            }
            let up = parent(prefix);
            if up.is_empty() {
                break;
            }
            prefix = up;
        }
    }
    for (path, _) in related {
        keys.insert(posting(TAG_PATH, path));
    }
    keys
}

/// Whether `envelope` is provably about every scope path: an
/// `explain_impact` or `find_references` result whose changed-path subject
/// is exactly the scope, an impact between two retained snapshots that
/// changed every scope path, or references in a retained snapshot that
/// holds every scope path.
pub(super) fn envelope_is_scoped(
    store: &CollaborationStore,
    envelope: &AnalysisEnvelope,
    scope: &[Vec<u8>],
) -> Result<bool, ContextError> {
    if !matches!(
        envelope.operation,
        Operation::ExplainImpact | Operation::FindReferences
    ) {
        return Ok(false);
    }
    let subjects = [Some(&envelope.subject), envelope.base_subject.as_ref()];
    let scope_text: Option<Vec<String>> = scope
        .iter()
        .map(|path| String::from_utf8(path.clone()).ok())
        .collect();
    if let Some(scope_text) = scope_text {
        let digest = crate::graph_impact::diff_digest(&scope_text);
        if subjects
            .iter()
            .flatten()
            .any(|subject| matches!(subject, Subject::ChangedPaths(d) if *d == digest))
        {
            return Ok(true);
        }
    }
    match (
        envelope.operation,
        &envelope.subject,
        &envelope.base_subject,
    ) {
        (Operation::ExplainImpact, Subject::Snapshot(result), Some(Subject::Snapshot(base))) => {
            let (Some(base), Some(result)) = (
                snapshot_entries(store, base)?,
                snapshot_entries(store, result)?,
            ) else {
                return Ok(false);
            };
            let changed = changed_paths(&base, &result);
            Ok(scope.iter().all(|path| changed.contains(path)))
        }
        (Operation::FindReferences, Subject::Snapshot(id), _) => {
            let Some(entries) = snapshot_entries(store, id)? else {
                return Ok(false);
            };
            Ok(scope.iter().all(|path| entries.contains_key(path)))
        }
        _ => Ok(false),
    }
}

fn noncharacter(c: char) -> bool {
    let code = c as u32;
    (0xFDD0..=0xFDEF).contains(&code) || code & 0xFFFE == 0xFFFE
}

/// A path as JSON: a string when it is representable in the canonical
/// profile, otherwise `{"hex": ...}` of its raw bytes.
pub(super) fn path_value(path: &[u8]) -> Value {
    match std::str::from_utf8(path) {
        Ok(text) if !text.chars().any(noncharacter) => Value::String(text.to_string()),
        _ => object(vec![("hex", text(&hex(path)))]),
    }
}
