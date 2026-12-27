//! Matching paths, aliases and hosts.

use super::{PathRoute, ROUTE_ALIAS_FILE, Route};
use std::path::Path;

/// The alias host recorded for `env_id`, if any.
pub fn route_alias(root: &Path, env_id: &str) -> Option<String> {
    std::fs::read_to_string(root.join(env_id).join(ROUTE_ALIAS_FILE))
        .ok()
        .map(|alias| alias.trim().to_ascii_lowercase())
        .filter(|alias| !alias.is_empty())
}

/// Whether `path` (a request target, query included) is under `prefix`: the
/// prefix itself, or followed by `/`, `?` or `#`, so `/api` never matches
/// `/apix`.
pub fn prefix_matches(prefix: &str, path: &str) -> bool {
    let path = path.split(['?', '#']).next().unwrap_or_default();
    match path.strip_prefix(prefix) {
        Some(rest) => rest.is_empty() || prefix.ends_with('/') || rest.starts_with('/'),
        None => false,
    }
}

/// The path route of `route` for `path`: the longest matching prefix.
pub fn select_path<'a>(route: &'a Route, path: &str) -> Option<&'a PathRoute> {
    route
        .paths
        .iter()
        .filter(|candidate| prefix_matches(&candidate.prefix, path))
        .max_by_key(|candidate| candidate.prefix.len())
}

/// The route for a `Host` header value: case-insensitive, port ignored.
pub fn lookup<'a>(routes: &'a [Route], host: &str) -> Option<&'a Route> {
    let host = host.trim().to_ascii_lowercase();
    let host = host
        .rsplit_once(':')
        .filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit()))
        .map_or(host.as_str(), |(name, _)| name);
    let host = host.trim_end_matches('.');
    routes.iter().find(|route| route.host == host)
}
