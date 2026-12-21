use super::*;

pub(in crate::explore) fn document_paths(
    root: &Path,
    deadline: Instant,
    tracked: bool,
) -> (Vec<String>, bool) {
    match git_listing(root, deadline, None, Some(tracked)) {
        GitListing::Listed(paths, reason) => (paths, reason.is_some()),
        _ => (Vec::new(), true),
    }
}
pub(in crate::explore) fn knowledge_paths(
    root: &Path,
    deadline: Instant,
    read: Option<&str>,
) -> (Vec<String>, bool) {
    // Ask Git for the literal candidate first. Never open caller-provided
    // paths. Misses can be aliases or IDs, so keep the full discovery path.
    if let Some(path) = read.and_then(|q| q.trim().split('#').next())
        && visible(path)
        && !path.contains('\0')
        && let GitListing::Listed(paths, None) = git_listing(root, deadline, Some(path), None)
        && paths.iter().any(|entry| entry.eq_ignore_ascii_case(path))
    {
        return (paths, false);
    }
    let listing = list_files(root, deadline);
    (listing.paths, listing.incomplete_reason.is_some())
}
