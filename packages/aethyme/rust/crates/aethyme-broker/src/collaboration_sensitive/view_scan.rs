//! Checking that a view matches its inventory.

use super::*;

#[cfg(unix)]
pub(super) fn strict_current_generation(path: &Path) -> Result<u64, ()> {
    let bytes = read_bounded_regular_file(path, 25)?;
    let text = bytes.strip_suffix(b"\n").ok_or(())?;
    let text = std::str::from_utf8(text).map_err(|_| ())?;
    let number = text
        .strip_prefix("gen-")
        .ok_or(())?
        .parse::<u64>()
        .map_err(|_| ())?;
    if number == 0 || text != format!("gen-{number}") {
        return Err(());
    }
    Ok(number)
}

#[cfg(not(unix))]
pub(super) fn strict_current_generation(_path: &Path) -> Result<u64, ()> {
    Err(())
}

pub(super) fn scan_view_tree(
    store: &CollaborationStore,
    group: &ViewGroup,
) -> Result<(BTreeMap<String, FileItem>, Vec<String>), SensitiveError> {
    let mut actual = Vec::new();
    let mut unknown = Vec::new();
    collect_view_tree(
        store,
        Path::new(group.relative_root.trim_end_matches('/')),
        &mut actual,
        &mut unknown,
    )?;
    Ok((
        actual
            .into_iter()
            .map(|item| (item.relative_path.clone(), item))
            .collect(),
        unknown,
    ))
}

pub(super) fn actual_view_matches_inventory(
    group: &ViewGroup,
    states: &BTreeMap<String, String>,
    actual: &BTreeMap<String, FileItem>,
    unknown: &[String],
) -> bool {
    if !unknown.is_empty() {
        return false;
    }
    if actual
        .keys()
        .any(|path| !group.items.iter().any(|item| item.relative_path == *path))
    {
        return false;
    }
    for item in &group.items {
        let Some(state) = states.get(&item.relative_path) else {
            return false;
        };
        match (actual.get(&item.relative_path), state.as_str()) {
            (Some(found), "pending")
                if found.sha256 == item.sha256
                    && found.bytes == item.bytes
                    && is_directory_item(&found.relative_path)
                        == is_directory_item(&item.relative_path) => {}
            (None, "deleted") => {}
            _ => return false,
        }
    }
    true
}
