//! The URL of a created resource.

use super::*;

/// The URL `gh` prints for a resource it just created in this repository.
///
/// Scoped to the asserted repository, so an unrelated link in the output -- one
/// quoted by an error message, one in a template -- cannot be read as proof
/// that something was created.
pub(super) fn created_resource_url(stdout: &str, repository: &str) -> Option<String> {
    let mut segments = repository.rsplit('/');
    let name = segments.next()?;
    let owner = segments.next()?;
    let needle = format!("/{owner}/{name}/").to_ascii_lowercase();
    stdout
        .split_whitespace()
        .find(|token| {
            let token = token.to_ascii_lowercase();
            token.starts_with("https://")
                && token.contains(&needle)
                && ["/issues/", "/pull/"].iter().any(|collection| {
                    token.rsplit_once(collection).is_some_and(|(_, number)| {
                        !number.is_empty() && number.chars().all(|digit| digit.is_ascii_digit())
                    })
                })
        })
        .map(str::to_string)
}

pub(super) fn created_resource_url_if_complete(
    stdout: &str,
    repository: &str,
    stdout_truncated: bool,
) -> Option<String> {
    (!stdout_truncated)
        .then(|| created_resource_url(stdout, repository))
        .flatten()
}
