//! Finding every workspace that uses the store.

use super::*;

/// Every workspace JJ knows: each name in a head view's working-copy map
/// must be indexed, present and readable (otherwise the pass stops: a
/// workspace on an unmounted volume is never dropped). Indexed workspaces
/// the views no longer name are added when present; one whose directory is
/// gone is a stale index entry (JJ keeps the entries of forgotten
/// workspaces), but one present with an unreadable checkout stops the pass.
pub(crate) fn discover_workspaces(
    repo: &Path,
    heads: &BTreeSet<String>,
) -> Result<Vec<Workspace>, WalkError> {
    let mut named = BTreeSet::new();
    for head in heads {
        if is_root(head) {
            continue;
        }
        let view = read_operation(repo, head)
            .and_then(|operation| operation.view)
            .ok_or(WalkError::OperationUnreadable)?;
        let bytes = read_bounded_by(&store(repo).join("views").join(view), MAX_VIEW_BYTES)
            .ok_or(WalkError::ViewUnreadable)?;
        named.extend(view_workspace_names(&bytes).ok_or(WalkError::ViewUnreadable)?);
    }
    let indexed = workspace_index(repo)?;
    let mut workspaces = Vec::new();
    for name in &named {
        let (_, root) = indexed
            .iter()
            .find(|(known, _)| known == name)
            .ok_or(WalkError::WorkspaceNotIndexed)?;
        workspaces.push(read_workspace(name, root)?);
    }
    for (name, root) in &indexed {
        if named.contains(name) {
            continue;
        }
        match read_workspace(name, root) {
            Ok(workspace) => workspaces.push(workspace),
            Err(WalkError::WorkspaceMissing) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(workspaces)
}
