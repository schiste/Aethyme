//! The repository argument, path spelling and event log.

use super::*;

/// Validate a `click.Path(exists=True, file_okay=False)` positional.
pub(in crate::repo_cli) fn require_repo_dir(parsed: &ParsedArgs) -> Result<PathBuf, String> {
    let Some(raw) = parsed.positionals.first() else {
        return Err("Missing argument 'REPO_PATH'.".to_string());
    };
    let path = PathBuf::from(raw);
    if !path.exists() {
        return Err(format!(
            "Invalid value for 'REPO_PATH': Directory '{raw}' does not exist."
        ));
    }
    if path.is_file() {
        return Err(format!(
            "Invalid value for 'REPO_PATH': Directory '{raw}' is a file."
        ));
    }
    Ok(path)
}

/// `str(pathlib.Path(raw))` — the shape Click echoes back for
/// `path_type=Path` arguments: no resolution, but pure-path
/// normalization (collapse `//`, drop `.` components and trailing `/`).
pub(in crate::repo_cli) fn py_path_str(raw: &str) -> String {
    let (root, remainder) = if let Some(stripped) = raw.strip_prefix('/') {
        // POSIX: exactly two leading slashes are preserved by pathlib.
        if raw.starts_with("//") && !raw.starts_with("///") {
            ("//", raw.trim_start_matches('/'))
        } else {
            ("/", stripped)
        }
    } else {
        ("", raw)
    };
    let parts: Vec<&str> = remainder
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.is_empty() {
        if root.is_empty() {
            ".".to_string()
        } else {
            root.to_string()
        }
    } else {
        format!("{root}{}", parts.join("/"))
    }
}

pub(in crate::repo_cli) fn append_event_or_error(
    repo: &Path,
    event_type: &str,
    payload: Value,
) -> Result<(), u8> {
    telemetry::append_event(repo, event_type, payload).map_err(|message| runtime_error(&message))
}
