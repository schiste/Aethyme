//! Which changed files can be examined.

use super::*;

/// Whether a path is parsed for imports at all.
fn is_parsed_for_imports(path: &str) -> bool {
    matches!(
        lang_of(path),
        Lang::TypeScript | Lang::JavaScript | Lang::Python | Lang::Rust | Lang::Php
    )
}

/// The candidate files whose imports at `head` the map cannot show in full: a
/// blob over the parse limit is listed but never read, a specifier over the
/// length limit is dropped, and a file nested past the parser's limit is
/// skipped. Each reads as "imports nothing", which would pass as clean.
pub(super) fn unreadable_candidates(
    main_root: &Path,
    head: &str,
    paths: &[&str],
) -> Result<Vec<String>, String> {
    let parsed: Vec<&str> = paths
        .iter()
        .copied()
        .filter(|path| is_parsed_for_imports(path))
        .collect();
    if parsed.is_empty() {
        return Ok(Vec::new());
    }
    let found = tree_oids(main_root, head, &parsed)?;
    let oids: Vec<[u8; 20]> = found.iter().map(|(_, oid)| *oid).collect();
    let sizes = blob_sizes(main_root, &oids)?;
    let mut unreadable = Vec::new();
    let mut to_read: Vec<(&str, [u8; 20])> = Vec::new();
    for ((path, oid), size) in found.iter().zip(sizes) {
        if size > MAX_PARSE_BYTES {
            unreadable.push(path.clone());
        } else {
            to_read.push((path.as_str(), *oid));
        }
    }
    let mut reader = main_graph::CatFile::spawn(main_root)?;
    for chunk in to_read.chunks(128) {
        let oids: Vec<[u8; 20]> = chunk.iter().map(|(_, oid)| *oid).collect();
        for ((path, _), blob) in chunk.iter().zip(reader.read_blobs(&oids)?) {
            let (_, incomplete) = extract_refs_checked(path, lang_of(path), &blob);
            if incomplete {
                unreadable.push((*path).to_string());
            }
        }
    }
    unreadable.sort();
    Ok(unreadable)
}

/// The forbidden `(target, from group, to group)` edges `path` has in `map`.
pub(super) fn forbidden_edges_of(
    policy: &BoundaryPolicy,
    map: &ImportMap,
    path: &str,
) -> BTreeSet<(String, String, String)> {
    imports_of(map, path)
        .into_iter()
        .flat_map(|(target, _, _)| {
            forbidden_pairs(policy, path, &target)
                .into_iter()
                .map(move |(from_group, to_group)| (target.clone(), from_group, to_group))
        })
        .collect()
}
