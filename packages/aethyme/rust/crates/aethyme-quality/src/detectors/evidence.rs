//! Shared applicability probes.

use super::DetectorApplicability;
use crate::walk::{detector_entries, py_suffix, read_file_safe};
use std::path::Path;

pub(crate) fn applies_to_extensions(
    repo_path: &Path,
    extensions: &[&str],
    description: &str,
) -> DetectorApplicability {
    let found = detector_entries(repo_path)
        .any(|entry| entry.is_file && extensions.contains(&py_suffix(&entry.path).as_str()));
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
    let found = detector_entries(repo_path).any(|entry| {
        if !entry.is_file || !extensions.contains(&py_suffix(&entry.path).as_str()) {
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
    let found = detector_entries(repo_path)
        .any(|entry| entry.is_file && entry.path.file_name().is_some_and(|name| name == file_name));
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
