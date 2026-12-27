//! Finding an entry in a tree as Git orders it.

use super::*;

/// The one entry named `name` in a tree, after checking the whole tree is in
/// Git's order: Git's lookup stops early in a sorted tree, `ls-tree` scans
/// all of it, and the two agree only on a well-formed tree.
pub(super) fn find_tree_entry(
    data: &[u8],
    hash: gix::hash::Kind,
    name: &[u8],
) -> Result<Option<(gix::objs::tree::EntryMode, gix::ObjectId)>, Fallback> {
    let mut previous: Option<(&[u8], bool)> = None;
    let mut found = None;
    for entry in gix::objs::TreeRefIter::from_bytes(data, hash) {
        let entry = entry.map_err(|_| Fallback::MalformedTree)?;
        let filename: &[u8] = entry.filename.as_ref();
        if filename.is_empty() || filename.contains(&b'/') {
            return Err(Fallback::MalformedTree);
        }
        let is_tree = entry.mode.is_tree();
        if previous.is_some_and(|(before, before_tree)| {
            git_tree_order(before, before_tree, filename, is_tree) != std::cmp::Ordering::Less
        }) {
            return Err(Fallback::MalformedTree);
        }
        if filename == name {
            if found.is_some() {
                return Err(Fallback::MalformedTree);
            }
            found = Some((entry.mode, entry.oid.to_owned()));
        }
        previous = Some((filename, is_tree));
    }
    Ok(found)
}

/// Git's tree entry order: names compared bytewise, a tree's name as if it
/// ended in `/`.
pub(super) fn git_tree_order(
    left: &[u8],
    left_tree: bool,
    right: &[u8],
    right_tree: bool,
) -> std::cmp::Ordering {
    let common = left.len().min(right.len());
    left[..common].cmp(&right[..common]).then_with(|| {
        let next = |name: &[u8], tree: bool| {
            name.get(common)
                .copied()
                .unwrap_or(if tree { b'/' } else { 0 })
        };
        next(left, left_tree).cmp(&next(right, right_tree))
    })
}

/// Git's `ref_rev_parse_rules`, in order.
pub(super) fn candidates(name: &str) -> [String; 6] {
    [
        name.to_string(),
        format!("refs/{name}"),
        format!("refs/tags/{name}"),
        format!("refs/heads/{name}"),
        format!("refs/remotes/{name}"),
        format!("refs/remotes/{name}/HEAD"),
    ]
}
