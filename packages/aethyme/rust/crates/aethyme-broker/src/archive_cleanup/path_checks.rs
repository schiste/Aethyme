//! Validating the relative paths of an intent.

use super::*;

pub(super) fn contained_relative_path(value: &str) -> bool {
    if value.is_empty()
        || value.starts_with('/')
        || value.contains('\\')
        || value.contains(':')
        || value.contains('\0')
    {
        return false;
    }
    value
        .split('/')
        .all(|component| !component.is_empty() && component != "." && component != "..")
}

pub(super) fn add_path_components(total: &mut usize, path: &str) -> Result<(), String> {
    let components = path.bytes().filter(|byte| *byte == b'/').count() + 1;
    if components > MAX_RELATIVE_PATH_COMPONENTS {
        return Err("archive cleanup path exceeds its component-depth bound".into());
    }
    *total = total
        .checked_add(components)
        .ok_or_else(|| "archive cleanup path-component count overflows".to_owned())?;
    if *total > MAX_TOTAL_PATH_COMPONENTS {
        return Err("archive cleanup paths exceed their total component bound".into());
    }
    Ok(())
}
