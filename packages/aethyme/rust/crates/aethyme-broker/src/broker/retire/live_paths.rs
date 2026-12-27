//! Resolving live checkout paths once per lane run.

use super::*;

/// Resolve the checkout paths of `sessions`, in order, by `deadline`
/// (`None` past it). Inside the retirement lane a path this run already
/// resolved for the same session and recorded path is reused, so the
/// repeated live-checkout checks of one archive cost a database read
/// instead of canonicalizing every live checkout again; outside the lane
/// every path is resolved.
pub(in super::super) fn resolve_live_paths_for_lane(
    sessions: &[Session],
    deadline: Option<Instant>,
) -> Option<Vec<crate::auto_cleanup::ResolvedWorktreePath>> {
    let cached = LANE_LIVE_PATHS.with(|cache| cache.borrow().is_some());
    if !cached {
        return crate::auto_cleanup::resolve_live_worktree_paths(sessions, deadline);
    }
    LANE_LIVE_PATHS.with(|cache| {
        let mut cache = cache.borrow_mut();
        let cache = cache.as_mut()?;
        let missing = sessions
            .iter()
            .filter(|session| !cache.contains_key(&(session.id, session.worktree_path.clone())))
            .cloned()
            .collect::<Vec<_>>();
        let reused = sessions.len() - missing.len();
        // The ones not resolved yet, in parallel (see
        // `resolve_live_worktree_paths`).
        let resolved = crate::auto_cleanup::resolve_live_worktree_paths(&missing, deadline)?;
        for (session, path) in missing.iter().zip(resolved) {
            cache.insert((session.id, session.worktree_path.clone()), path);
        }
        if reused > 0 {
            crate::phase_telemetry::add(
                "checkout_retirement_live_paths_reused",
                std::time::Duration::ZERO,
            );
        }
        sessions
            .iter()
            .map(|session| {
                cache
                    .get(&(session.id, session.worktree_path.clone()))
                    .cloned()
            })
            .collect()
    })
}
