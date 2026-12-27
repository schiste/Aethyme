//! The post-commit shim's target: advisories and the conflict radar.

use super::*;

/// The post-commit shim's target: print the conflict-radar warnings (if
/// any) to stderr. Purely informational — errors are swallowed and the
/// caller always exits 0, because a radar must never block a commit.
pub fn run_post_commit(cwd: &Path) {
    if let Ok(warnings) = conflict_radar(cwd) {
        for line in warnings {
            eprintln!("{line}");
        }
    }
    if let Ok(notices) = session_advisory_notices(cwd) {
        for line in notices {
            eprintln!("{line}");
        }
    }
}

/// Advisory notices for the live session owning this worktree. Delivery is
/// counted without storing task text, arguments, paths, evidence, or output.
/// Called after the conflict radar so post-commit output reflects the new
/// commit first and durable integration drift second.
pub fn session_advisory_notices(cwd: &Path) -> Result<Vec<String>, HooksError> {
    let checkout = GitRepo::discover(cwd)?;
    let main_root = checkout.main_root()?;
    if !main_root.join(crate::BROKER_DB_RELPATH).exists() {
        return Ok(Vec::new());
    }
    let mut store = BrokerStore::open_in_repo(&main_root)?;
    let Some(session) = store.session_for_worktree(checkout.root().to_string_lossy().as_ref())?
    else {
        return Ok(Vec::new());
    };
    let advisories = store.outstanding_advisories_for_session(session.id)?;
    store.record_advisories_shown(&advisories, crate::AdvisoryDeliverySurface::PostCommit)?;
    Ok(crate::advisories::session_notice_lines(&advisories))
}

/// Compare the files changed in HEAD against other live sessions'
/// leases and describe each overlapping session. Silent (empty) when the
/// broker database does not exist — the radar only speaks where the
/// broker is actually in use.
pub fn conflict_radar(cwd: &Path) -> Result<Vec<String>, HooksError> {
    let checkout = GitRepo::discover(cwd)?;
    let main_root = checkout.main_root()?;
    if !main_root.join(crate::BROKER_DB_RELPATH).exists() {
        return Ok(Vec::new());
    }
    let changed = checkout.head_changed_files()?;
    if changed.is_empty() {
        return Ok(Vec::new());
    }

    let store = BrokerStore::open_in_repo(&main_root)?;
    // Exclude this checkout's own session: its leases naturally cover
    // the files it just committed. Worktree paths are stored exactly as
    // `GitRepo::root()` renders them, so string equality is the match.
    let own_worktree = checkout.root().to_string_lossy().into_owned();
    let live = store.live_sessions()?;
    let own_session = live
        .iter()
        .find(|session| session.worktree_path == own_worktree)
        .map(|session| session.id);
    let sessions: HashMap<i64, crate::types::Session> = live
        .into_iter()
        .filter(|session| session.worktree_path != own_worktree)
        .map(|session| (session.id, session))
        .collect();

    let mut per_session: BTreeMap<i64, BTreeSet<String>> = BTreeMap::new();
    for lease in store.active_leases()? {
        if !sessions.contains_key(&lease.session_id) {
            continue;
        }
        for file in &changed {
            if crate::leases::paths_overlap(&lease.path, file) {
                per_session
                    .entry(lease.session_id)
                    .or_default()
                    .insert(file.clone());
            }
        }
    }

    // Conflicting sessions first; a shared file list is capped, because a
    // pair carrying the same inherited diff can share over a thousand files.
    let mut ranked: Vec<(bool, i64, Vec<String>, Vec<String>)> = per_session
        .into_iter()
        .map(|(session_id, files)| {
            let conflicting: Vec<String> = own_session
                .and_then(|own| {
                    crate::overlap_pairs::cached_conflicting_paths(&store, own, session_id)
                })
                .unwrap_or_default()
                .into_iter()
                .filter(|path| files.contains(path))
                .collect();
            (
                !conflicting.is_empty(),
                session_id,
                conflicting,
                files.into_iter().collect(),
            )
        })
        .collect();
    ranked.sort_by(|left, right| right.0.cmp(&left.0).then(left.1.cmp(&right.1)));

    let mut warnings = Vec::new();
    // The same bounded read as every other overlap. A commit waits on this hook,
    // so it has the hook budget, and only the first few sessions are read.
    let mut diff_requests = Vec::new();
    if crate::overlap_diff::enabled(&main_root) {
        for (conflicts, session_id, conflicting, files) in
            ranked.iter().take(crate::overlap_diff::max_holders())
        {
            let paths = if *conflicts { conflicting } else { files };
            diff_requests.push(crate::overlap_diff::HolderRequest::new(
                &sessions[session_id],
                false,
                paths
                    .iter()
                    .take(crate::overlap_pairs::OVERLAP_SAMPLE_PATHS)
                    .cloned()
                    .collect(),
            ));
        }
    }
    let diffs =
        crate::overlap_diff::read_all(&main_root, diff_requests, crate::overlap_diff::HOOK_BUDGET);
    let mut seen = own_session.map(|own| crate::agent_hook::SeenState::load(&main_root, own));
    let mut diffs = diffs.into_iter();
    for (conflicts, session_id, conflicting, files) in ranked {
        let task = sessions[&session_id]
            .task
            .as_deref()
            .map(|task| format!(" ({task:?})"))
            .unwrap_or_default();
        let shown: Vec<&String> = if conflicts {
            conflicting.iter()
        } else {
            files.iter()
        }
        .take(crate::overlap_pairs::OVERLAP_SAMPLE_PATHS)
        .collect();
        let total = if conflicts {
            conflicting.len()
        } else {
            files.len()
        };
        let more = if total > shown.len() {
            format!(" (+{} more)", total - shown.len())
        } else {
            String::new()
        };
        let list = shown
            .iter()
            .map(|path| path.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        warnings.push(if conflicts {
            format!(
                "⚠ aethyme conflict radar: session {session_id}{task} would conflict with \
                 this commit on: {list}{more}"
            )
        } else {
            format!(
                "⚠ aethyme conflict radar: session {session_id}{task} is also editing files \
                 this commit touches: {list}{more}"
            )
        });
        if let Some(mut report) = diffs.next() {
            if let Some(seen) = seen.as_mut() {
                crate::overlap_diff::mark_shown(&mut report, seen);
            }
            warnings.push(crate::overlap_diff::render(&report, "  "));
        }
    }
    if let Some(seen) = seen.as_mut() {
        seen.save();
    }
    Ok(warnings)
}
