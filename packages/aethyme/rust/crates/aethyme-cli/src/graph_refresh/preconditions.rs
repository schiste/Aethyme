//! Broker sessions and leases a refresh depends on.

use super::*;

pub(super) fn broker_preconditions_required(
    main_root: &Path,
    common: &Path,
    database: &Path,
) -> Result<bool, String> {
    let observed = |path: &Path| match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!(
            "cannot inspect broker state {}: {error}",
            path.display()
        )),
    };
    let selected = observed(database)?;
    let marker =
        observed(&common.join(aethyme_graph_storage::write_guard::BROKER_MANAGED_GRAPH_MARKER))?;
    let legacy = observed(&main_root.join(aethyme_broker::BROKER_DB_RELPATH))?;
    if selected.is_none() && (marker.is_some() || legacy.is_some()) {
        return Err("managed graph refresh requires its selected broker database; inspect the configured broker database path before retrying".into());
    }
    if selected
        .as_ref()
        .is_some_and(|metadata| !metadata.is_file() || metadata.file_type().is_symlink())
    {
        return Err("selected broker database is not an ordinary file".into());
    }
    Ok(selected.is_some())
}

pub(super) fn broker_preconditions(
    repo: &Path,
    planned_paths: &BTreeSet<String>,
) -> Result<(Vec<GraphSessionPrecondition>, Vec<GraphLeasePrecondition>), String> {
    let repository = GitRepo::discover(repo).map_err(|error| error.to_string())?;
    let main_root = repository.main_root().map_err(|error| error.to_string())?;
    let database = aethyme_broker::broker_db_path(&main_root).map_err(|error| error.to_string())?;
    let common = repository
        .git_common_dir()
        .map_err(|error| error.to_string())?;
    if !broker_preconditions_required(&main_root, &common, &database)? {
        return Ok((Vec::new(), Vec::new()));
    }
    let broker = Broker::open_snapshot(repo).map_err(|error| error.to_string())?;
    let status = broker
        .status_snapshot(now_ms())
        .map_err(|error| error.to_string())?;
    // The refresh runs *inside* one session's worktree, and that session is the
    // one asking for it. Counting it as a concurrent writer makes the blocker
    // self-inflicted: a solo agent can never satisfy it without closing its own
    // session first, and that close moves the ownership baseline and silently
    // costs the session its pending commits (#294). Measured twice in one
    // evening with exactly one live session on the host -- its own.
    //
    // Excluding only *this* checkout's session is safe because the hazard the
    // blocker guards, an edit landing while fragments are generated, is already
    // covered for this worktree by the overlapping-dirty-paths check above,
    // which reads the same tree this refresh regenerates from. Every other
    // session stays blocking: their edits are invisible from here, so their
    // concurrency is exactly what this check is for.
    let requesting_worktree = std::fs::canonicalize(repo).ok();
    let is_requesting_session = |worktree_path: &str| match requesting_worktree.as_ref() {
        // Without a resolvable path, fail closed and keep the session blocking.
        None => false,
        Some(requesting) => std::fs::canonicalize(worktree_path)
            .map(|path| path == *requesting)
            .unwrap_or(false),
    };
    let mut sessions = status
        .agents
        .into_iter()
        .filter(|agent| !agent.derived_status.is_closed())
        .filter(|agent| !is_requesting_session(&agent.session.worktree_path))
        .map(|agent| GraphSessionPrecondition {
            session_id: agent.session.id,
            status: agent.derived_status,
        })
        .collect::<Vec<_>>();
    sessions.sort_by_key(|session| session.session_id);
    let mut leases = status
        .leases
        .into_iter()
        .filter(|lease| {
            lease.released_at.is_none()
                && planned_paths
                    .iter()
                    .any(|path| paths_overlap(&lease.path, path))
        })
        .map(|lease| GraphLeasePrecondition {
            session_id: lease.session_id,
            path: lease.path,
            kind: lease.kind,
        })
        .collect::<Vec<_>>();
    leases.sort_by(|left, right| {
        left.session_id
            .cmp(&right.session_id)
            .then_with(|| left.path.cmp(&right.path))
    });
    Ok((sessions, leases))
}
