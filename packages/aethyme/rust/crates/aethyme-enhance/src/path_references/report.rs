//! Recording references that do not resolve, and reading their inputs.

use super::*;

/// Judge one configured path that should name something in the tree.
pub(in crate::path_references) fn check(
    tree: &Tree<'_>,
    file: &'static str,
    key: String,
    path: &str,
    found: &mut Vec<UnresolvedPathReference>,
) {
    let path = path.trim();
    if path.is_empty() || Path::new(path).is_absolute() {
        return;
    }
    let path = path.trim_start_matches("./");
    let kind = if is_glob(path) {
        (!tree.glob_matches_anything(path)).then_some(UnresolvedKind::GlobMatchesNothing)
    } else {
        (!tree.exists(path)).then_some(UnresolvedKind::Missing)
    };
    if let Some(kind) = kind {
        found.push(UnresolvedPathReference {
            file,
            key,
            path: path.to_string(),
            kind,
        });
    }
}

pub(in crate::path_references) fn unreadable(
    file: &'static str,
    reason: String,
) -> UnresolvedPathReference {
    UnresolvedPathReference {
        file,
        key: String::new(),
        path: reason,
        kind: UnresolvedKind::Unreadable,
    }
}

pub(in crate::path_references) fn read_json(
    repo: &Path,
    file: &'static str,
    found: &mut Vec<UnresolvedPathReference>,
) -> Option<Value> {
    let text = std::fs::read_to_string(repo.join(file)).ok()?;
    match pyjson::loads(&text) {
        Ok(payload) => Some(payload),
        Err(_) => {
            found.push(unreadable(file, "invalid JSON".into()));
            None
        }
    }
}

pub(in crate::path_references) fn strings(value: Option<&Value>) -> Vec<(usize, &str)> {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| match item {
                Value::Str(text) => Some((index, text.as_str())),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}
