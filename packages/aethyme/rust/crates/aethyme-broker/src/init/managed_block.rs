//! Locating and replacing the managed `.gitignore` block.

pub(super) fn has_unterminated_managed_gitignore_block(existing: &str) -> bool {
    existing.contains(crate::runtime_paths::MANAGED_GITIGNORE_BEGIN_MARKER)
        && managed_gitignore_block_range(existing).is_none()
}

pub(super) fn gitignore_contract_satisfied(existing: &str, managed_block: &str) -> bool {
    if let Some((start, end)) = managed_gitignore_block_range(existing) {
        return existing[start..end].lines().eq(managed_block.lines());
    }
    if has_unterminated_managed_gitignore_block(existing) {
        return false;
    }
    managed_block
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .all(|required| existing.lines().any(|have| have.trim() == required))
}

fn managed_gitignore_block_range(existing: &str) -> Option<(usize, usize)> {
    let start = existing.find(crate::runtime_paths::MANAGED_GITIGNORE_BEGIN_MARKER)?;
    let end_marker =
        start + existing[start..].find(crate::runtime_paths::MANAGED_GITIGNORE_END_LINE)?;
    let mut end = end_marker + crate::runtime_paths::MANAGED_GITIGNORE_END_LINE.len();
    if existing.as_bytes().get(end) == Some(&b'\r') {
        end += 1;
    }
    if existing.as_bytes().get(end) == Some(&b'\n') {
        end += 1;
    }
    Some((start, end))
}

pub(super) fn replace_managed_gitignore_block(
    existing: &str,
    managed_block: &str,
) -> Option<String> {
    let (start, end) = managed_gitignore_block_range(existing)?;
    let mut updated = String::with_capacity(existing.len() + managed_block.len());
    updated.push_str(&existing[..start]);
    updated.push_str(managed_block);
    updated.push_str(&existing[end..]);
    Some(updated)
}
