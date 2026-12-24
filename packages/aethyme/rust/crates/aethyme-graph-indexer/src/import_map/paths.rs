//! Repository path arithmetic.

use super::*;

pub(in crate::import_map) fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

// --- path helpers ---------------------------------------------------------

pub(in crate::import_map) fn dirname(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}

pub(in crate::import_map) fn join(directory: &str, relative: &str) -> String {
    if directory.is_empty() {
        relative.to_string()
    } else if relative.is_empty() {
        directory.to_string()
    } else {
        format!("{directory}/{relative}")
    }
}

/// Collapse `.` and `..`; `None` when the path leaves the repository.
pub(in crate::import_map) fn normalize(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}
