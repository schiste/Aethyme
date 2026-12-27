//! Parsing file URLs and local paths.

use super::*;

pub(super) fn parse_file_url(
    rest: &str,
    repo_root: &Path,
    role: &'static str,
) -> Result<ParsedRemoteUrl, RemoteTargetError> {
    let without_suffix = strip_query_and_fragment(rest);
    let path = if without_suffix.starts_with('/') {
        without_suffix.to_string()
    } else if let Some((host, path)) = without_suffix.split_once('/') {
        if !matches!(host, "" | "localhost") {
            return Err(RemoteTargetError::InvalidUrl {
                role,
                reason: "file URLs must be local",
            });
        }
        format!("/{path}")
    } else {
        return Err(RemoteTargetError::InvalidUrl {
            role,
            reason: "missing local repository path",
        });
    };
    let mut parsed = parse_local_path(&path, repo_root, RemoteUrlSyntax::File, role)?;
    parsed.sanitized_url = format!("file://{}", parsed.repository_path);
    Ok(parsed)
}

pub(super) fn parse_local_path(
    value: &str,
    repo_root: &Path,
    syntax: RemoteUrlSyntax,
    role: &'static str,
) -> Result<ParsedRemoteUrl, RemoteTargetError> {
    let value = strip_query_and_fragment(value);
    if value.is_empty() {
        return Err(RemoteTargetError::InvalidUrl {
            role,
            reason: "missing local repository path",
        });
    }
    let path = Path::new(value);
    let absolute = if path.is_absolute() {
        normalize_local_components(path)
    } else {
        normalize_local_components(&repo_root.join(path))
    };
    let mut repository_path = absolute.to_string_lossy().into_owned();
    strip_dot_git(&mut repository_path);
    if repository_path.is_empty() {
        return Err(RemoteTargetError::InvalidUrl {
            role,
            reason: "missing local repository path",
        });
    }
    Ok(ParsedRemoteUrl {
        normalized_host: "local".into(),
        coordination_key: format!("local:{repository_path}"),
        sanitized_url: repository_path.clone(),
        repository_path,
        syntax,
    })
}

fn normalize_local_components(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            component => normalized.push(component.as_os_str()),
        }
    }
    normalized
}
