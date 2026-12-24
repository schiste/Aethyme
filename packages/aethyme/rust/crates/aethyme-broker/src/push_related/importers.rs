//! Importers that remain or were deleted.

use super::*;

/// Importers (or, with `data`, readers that name it in a string literal), in
/// the map a path was deleted from, that still exist at the pushed HEAD, are
/// not part of the change and (when the map was corrected for the HEAD) still
/// hold a reference of that kind that resolves to nothing.
pub(super) fn still_importers(
    old_importers: &HashMap<String, Vec<(String, bool)>>,
    current: &ImportMap,
    path: &str,
    in_diff: &HashSet<&str>,
    exact: bool,
    data: bool,
) -> Vec<String> {
    old_importers
        .get(path)
        .into_iter()
        .flatten()
        .filter(|(_, is_data)| *is_data == data)
        .map(|(importer, _)| importer)
        .filter(|importer| !in_diff.contains(importer.as_str()))
        .filter(|importer| {
            current
                .file_index(importer)
                .map(|index| &current.files[index])
                .is_some_and(|file| {
                    !exact
                        || file.refs.iter().any(|reference| {
                            reference.targets.is_empty()
                                && if data {
                                    reference.kind == EdgeKind::DataRef
                                } else {
                                    reference.kind != EdgeKind::DataRef
                                        && (reference.spec.starts_with('.')
                                            || reference.spec.starts_with("@/")
                                            || reference.spec.starts_with("~/"))
                                }
                        })
                })
        })
        .cloned()
        .collect()
}

/// Importers of every path the change deletes or renames away, from `map`,
/// each with whether it reads the path as data rather than importing it.
pub(super) fn deleted_importers(
    map: &ImportMap,
    changed: &[(String, Change)],
) -> HashMap<String, Vec<(String, bool)>> {
    let gone: Vec<&str> = changed
        .iter()
        .filter_map(|(path, change)| match change {
            Change::Deleted => Some(path.as_str()),
            Change::Renamed { from } => Some(from.as_str()),
            _ => None,
        })
        .collect();
    if gone.is_empty() {
        return HashMap::new();
    }
    let query = map.query();
    gone.into_iter()
        .map(|path| {
            let importers = query
                .related(path)
                .importers
                .into_iter()
                .map(|hit| {
                    let data = hit.reason == "data";
                    (hit.path, data)
                })
                .collect();
            (path.to_string(), importers)
        })
        .collect()
}
