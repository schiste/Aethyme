//! Comparing graph file sets and paths.

use super::*;

pub(super) fn compare_graph_files(
    before: &BTreeMap<String, GraphFileBytes>,
    after: &BTreeMap<String, GraphFileBytes>,
) -> Vec<GraphFileChange> {
    let paths = before
        .keys()
        .chain(after.keys())
        .cloned()
        .collect::<BTreeSet<_>>();
    paths
        .into_iter()
        .filter_map(|path| {
            let old = before.get(&path);
            let new = after.get(&path);
            if old.is_some_and(|old| {
                new.is_some_and(|new| old.bytes == new.bytes && old.mode == new.mode)
            }) {
                return None;
            }
            Some(GraphFileChange {
                path,
                action: match (old, new) {
                    (None, Some(_)) => GraphFileAction::Create,
                    (Some(_), None) => GraphFileAction::Delete,
                    (Some(_), Some(_)) => GraphFileAction::Update,
                    (None, None) => unreachable!(),
                },
                before_sha256: old.map(|file| sha256(&file.bytes)),
                after_sha256: new.map(|file| sha256(&file.bytes)),
                before_mode: old.map(|file| file.mode.clone()),
                after_mode: new.map(|file| file.mode.clone()),
            })
        })
        .collect()
}

pub(super) fn same_file(left: Option<&GraphFileBytes>, right: Option<&GraphFileBytes>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => left.bytes == right.bytes && left.mode == right.mode,
        _ => false,
    }
}

pub(super) fn path_crosses_symlink(repo: &Path, relative: &str) -> Result<bool, String> {
    let mut current = repo.to_path_buf();
    for component in Path::new(relative).components() {
        current.push(component.as_os_str());
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => return Ok(true),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(format!("inspect graph output path {relative}: {error}")),
        }
    }
    Ok(false)
}

pub(super) fn paths_overlap(left: &str, right: &str) -> bool {
    let left = left.trim_end_matches('/');
    let right = right.trim_end_matches('/');
    left == right
        || right
            .strip_prefix(left)
            .is_some_and(|suffix| suffix.starts_with('/'))
        || left
            .strip_prefix(right)
            .is_some_and(|suffix| suffix.starts_with('/'))
}
