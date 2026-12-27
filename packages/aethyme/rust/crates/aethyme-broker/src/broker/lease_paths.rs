//! Normalising lease paths and ordering planned overlaps.

use super::*;

pub(crate) fn normalize_lease_path(path: &str) -> Result<String, BrokerOpError> {
    let invalid = |reason: &str| BrokerOpError::InvalidLeasePath {
        path: path.to_string(),
        reason: reason.to_string(),
    };
    if path.is_empty() {
        return Err(invalid("path must not be empty"));
    }
    if path.contains('\0') {
        return Err(invalid("path must not contain NUL"));
    }
    if Path::new(path).is_absolute() {
        return Err(invalid("path must be repository-relative"));
    }

    let directory = path.ends_with('/');
    let segments = path.split('/').collect::<Vec<_>>();
    for (index, segment) in segments.iter().enumerate() {
        let final_directory_marker = directory && index + 1 == segments.len();
        if segment.is_empty() && !final_directory_marker {
            return Err(invalid("empty path segments are ambiguous"));
        }
        if matches!(*segment, "." | "..") {
            return Err(invalid("`.` and `..` path segments are ambiguous"));
        }
    }
    Ok(path.to_string())
}

pub(super) fn normalize_planned_paths(paths: &[String]) -> Result<Vec<String>, BrokerOpError> {
    let mut normalized = paths
        .iter()
        .map(|path| normalize_lease_path(path))
        .collect::<Result<Vec<_>, _>>()?;
    normalized.sort();
    normalized.dedup();
    Ok(normalized)
}

pub(super) fn lease_plan_overlap_order(
    a: &LeasePlanOverlap,
    b: &LeasePlanOverlap,
) -> std::cmp::Ordering {
    (
        a.session_id,
        a.path.as_str(),
        a.kind.as_str(),
        a.relation,
        a.expires_at,
    )
        .cmp(&(
            b.session_id,
            b.path.as_str(),
            b.kind.as_str(),
            b.relation,
            b.expires_at,
        ))
}
