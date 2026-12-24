//! Shared applicability probes.

use super::DetectorApplicability;
use crate::walk::{py_suffix, read_file_safe, rglob_all, should_skip_file};
use std::path::Path;

pub(crate) fn applies_to_extensions(
    repo_path: &Path,
    extensions: &[&str],
    description: &str,
) -> DetectorApplicability {
    let found = rglob_all(repo_path).into_iter().any(|entry| {
        entry.is_file
            && !should_skip_file(&entry.path)
            && extensions.contains(&py_suffix(&entry.path).as_str())
    });
    if found {
        DetectorApplicability::Applicable {
            evidence: format!("tracked snapshot contains {description}"),
        }
    } else {
        DetectorApplicability::NotApplicable {
            reason: format!("tracked snapshot contains no {description}"),
        }
    }
}

pub(crate) fn applies_to_content(
    repo_path: &Path,
    extensions: &[&str],
    markers: &[&str],
    description: &str,
) -> DetectorApplicability {
    let found = rglob_all(repo_path).into_iter().any(|entry| {
        if !entry.is_file
            || should_skip_file(&entry.path)
            || !extensions.contains(&py_suffix(&entry.path).as_str())
        {
            return false;
        }
        read_file_safe(&entry.path)
            .map(|content| markers.iter().any(|marker| content.contains(marker)))
            .unwrap_or(false)
    });
    if found {
        DetectorApplicability::Applicable {
            evidence: format!("tracked snapshot contains {description}"),
        }
    } else {
        DetectorApplicability::NotApplicable {
            reason: format!("tracked snapshot contains no {description}"),
        }
    }
}

pub(crate) fn applies_to_named_file(
    repo_path: &Path,
    file_name: &str,
    description: &str,
) -> DetectorApplicability {
    let found = rglob_all(repo_path).into_iter().any(|entry| {
        entry.is_file
            && !should_skip_file(&entry.path)
            && entry.path.file_name().is_some_and(|name| name == file_name)
    });
    if found {
        DetectorApplicability::Applicable {
            evidence: format!("tracked snapshot contains {description}"),
        }
    } else {
        DetectorApplicability::NotApplicable {
            reason: format!("tracked snapshot contains no {description}"),
        }
    }
}
