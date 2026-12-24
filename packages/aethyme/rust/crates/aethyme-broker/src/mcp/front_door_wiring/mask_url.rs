#[cfg(test)]
use super::*;

/// A URL without its user information, query or fragment.
pub(super) fn mask_url(text: &str) -> String {
    let Some((scheme, rest)) = text.split_once("://") else {
        return text.to_string();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let userinfo = if host.len() == authority.len() {
        ""
    } else {
        "***@"
    };
    let (path, trailer) = match tail.find(['?', '#']) {
        Some(index) => (&tail[..index], "?***"),
        None => (tail, ""),
    };
    format!("{scheme}://{userinfo}{host}{path}{trailer}")
}

#[cfg(test)]
pub fn mask_arg_for_tests(items: &[&str]) -> Vec<String> {
    let owned: Vec<String> = items.iter().map(ToString::to_string).collect();
    mask_arg_list(&owned)
}

#[cfg(test)]
pub fn masked_for_tests(kind: FileKind, text: &str) -> String {
    masked(kind, text)
}

/// Any string value outside `args`: a bearer credential is hidden whole, a
/// URL loses its credentials.
pub(super) fn mask_text(text: &str) -> String {
    if text.to_ascii_lowercase().contains("bearer ") {
        "***".to_string()
    } else if text.contains("://") {
        mask_url(text)
    } else {
        text.to_string()
    }
}
