//! Recognising scp-like URLs and trimming query text.

pub(super) fn strip_query_and_fragment(value: &str) -> &str {
    value.split(['?', '#']).next().unwrap_or_default()
}

pub(super) fn looks_like_scp(value: &str) -> bool {
    let Some((authority, path)) = value.split_once(':') else {
        return false;
    };
    !authority.is_empty()
        && !path.is_empty()
        && !authority.contains('/')
        && !authority.eq_ignore_ascii_case("file")
}
