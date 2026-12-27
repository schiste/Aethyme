//! Normalising hosts and repository paths.

use super::*;

pub(super) fn normalize_host(
    host: &str,
    scheme: &str,
    role: &'static str,
) -> Result<String, RemoteTargetError> {
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return Err(RemoteTargetError::InvalidUrl {
            role,
            reason: "missing or invalid host",
        });
    }
    let mut host = host.to_ascii_lowercase();
    for suffix in match scheme {
        "http" => [":80", ""],
        "https" => [":443", ""],
        "ssh" => [":22", ""],
        "git" => [":9418", ""],
        _ => ["", ""],
    } {
        if !suffix.is_empty() && host.ends_with(suffix) {
            host.truncate(host.len() - suffix.len());
            break;
        }
    }
    if host.is_empty() {
        return Err(RemoteTargetError::InvalidUrl {
            role,
            reason: "missing or invalid host",
        });
    }
    Ok(host)
}

pub(super) fn normalize_repository_path(value: &str) -> Result<String, &'static str> {
    let mut value = value.trim_matches('/').to_string();
    strip_dot_git(&mut value);
    if value.is_empty() {
        return Err("missing repository path");
    }
    if value.split('/').any(|part| {
        part.is_empty() || matches!(part, "." | "..") || part.chars().any(char::is_control)
    }) {
        return Err("repository path contains an invalid segment");
    }
    Ok(value)
}

pub(super) fn canonical_repository_path(normalized_host: &str, repository_path: &str) -> String {
    if normalized_host == "github.com" {
        repository_path.to_ascii_lowercase()
    } else {
        repository_path.to_string()
    }
}

pub(super) fn strip_dot_git(value: &mut String) {
    while value.ends_with('/') {
        value.pop();
    }
    if value.ends_with(".git") {
        value.truncate(value.len() - 4);
    }
}
