use super::*;

pub(crate) fn parse_spec(word: &str) -> Option<PackageSpec> {
    let (name, version) = match word.strip_prefix('@') {
        Some(rest) => match rest.split_once('@') {
            Some((name, version)) => (format!("@{name}"), Some(version.to_string())),
            None => (word.to_string(), None),
        },
        None => match word.split_once('@') {
            Some((name, version)) => (name.to_string(), Some(version.to_string())),
            None => (word.to_string(), None),
        },
    };
    let body = name.strip_prefix('@').unwrap_or(&name);
    let scoped_ok = !name.starts_with('@') || body.matches('/').count() == 1;
    let unscoped_ok = name.starts_with('@') || !body.contains('/');
    let chars_ok = !body.is_empty()
        && !body.starts_with('.')
        && body.chars().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.' | '~' | '/')
        });
    (scoped_ok && unscoped_ok && chars_ok).then_some(PackageSpec {
        name,
        version: version.filter(|version| !version.is_empty()),
    })
}
