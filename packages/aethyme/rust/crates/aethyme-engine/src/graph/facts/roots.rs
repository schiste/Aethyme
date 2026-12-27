//! Normalising root paths.

pub(super) fn normalize_prefix(value: &str) -> String {
    let trimmed = value.trim_end_matches('/');
    format!("{trimmed}/")
}

pub(super) fn normalize_roots(values: &[String]) -> Vec<String> {
    values
        .iter()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(|value| value.trim_end_matches('/').to_string())
        .collect()
}
