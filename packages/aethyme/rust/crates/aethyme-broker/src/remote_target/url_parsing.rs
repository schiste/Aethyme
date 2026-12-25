//! Parsing network remote URLs.

use super::*;

pub(super) fn parse_remote_url(
    value: &str,
    repo_root: &Path,
    role: &'static str,
) -> Result<ParsedRemoteUrl, RemoteTargetError> {
    if let Some((scheme, rest)) = value.split_once("://") {
        if scheme.eq_ignore_ascii_case("http") {
            return parse_network_url("http", rest, RemoteUrlSyntax::Http, role);
        }
        if scheme.eq_ignore_ascii_case("https") {
            return parse_network_url("https", rest, RemoteUrlSyntax::Https, role);
        }
        if scheme.eq_ignore_ascii_case("ssh") {
            return parse_network_url("ssh", rest, RemoteUrlSyntax::Ssh, role);
        }
        if scheme.eq_ignore_ascii_case("git+ssh") {
            return parse_network_url("ssh", rest, RemoteUrlSyntax::Ssh, role);
        }
        if scheme.eq_ignore_ascii_case("git") {
            return parse_network_url("git", rest, RemoteUrlSyntax::Git, role);
        }
        if scheme.eq_ignore_ascii_case("file") {
            return parse_file_url(rest, repo_root, role);
        }
        return Err(RemoteTargetError::InvalidUrl {
            role,
            reason: "supported schemes are http, https, ssh, git, and file",
        });
    }
    if looks_like_scp(value) {
        return parse_scp_url(value, role);
    }
    parse_local_path(value, repo_root, RemoteUrlSyntax::LocalPath, role)
}

fn parse_network_url(
    scheme: &'static str,
    rest: &str,
    syntax: RemoteUrlSyntax,
    role: &'static str,
) -> Result<ParsedRemoteUrl, RemoteTargetError> {
    let without_suffix = strip_query_and_fragment(rest);
    let (authority, raw_path) =
        without_suffix
            .split_once('/')
            .ok_or(RemoteTargetError::InvalidUrl {
                role,
                reason: "missing repository path",
            })?;
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let normalized_host = normalize_host(host, scheme, role)?;
    let repository_path = normalize_repository_path(raw_path)
        .map_err(|reason| RemoteTargetError::InvalidUrl { role, reason })?;
    let coordination_key = format!(
        "{normalized_host}/{}",
        canonical_repository_path(&normalized_host, &repository_path)
    );
    let sanitized_url = format!("{scheme}://{normalized_host}/{repository_path}");
    Ok(ParsedRemoteUrl {
        normalized_host,
        repository_path,
        coordination_key,
        sanitized_url,
        syntax,
    })
}

fn parse_scp_url(value: &str, role: &'static str) -> Result<ParsedRemoteUrl, RemoteTargetError> {
    let without_suffix = strip_query_and_fragment(value);
    let (authority, raw_path) =
        without_suffix
            .split_once(':')
            .ok_or(RemoteTargetError::InvalidUrl {
                role,
                reason: "missing SCP repository path",
            })?;
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let normalized_host = normalize_host(host, "ssh", role)?;
    let repository_path = normalize_repository_path(raw_path)
        .map_err(|reason| RemoteTargetError::InvalidUrl { role, reason })?;
    Ok(ParsedRemoteUrl {
        coordination_key: format!(
            "{normalized_host}/{}",
            canonical_repository_path(&normalized_host, &repository_path)
        ),
        sanitized_url: format!("{normalized_host}:{repository_path}"),
        normalized_host,
        repository_path,
        syntax: RemoteUrlSyntax::Scp,
    })
}
