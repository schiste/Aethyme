//! Tell the agent about other sessions before it writes a file.

use super::*;

/// Tell the agent, before it edits a file, that another live session is
/// changing the same file: who, what, where, whether Git would conflict, and
/// the command that reaches that agent.
///
/// Informative only, in every promote mode. Leases are a coordination
/// channel, not a lock: an agent that is told about the other session can
/// decide to coordinate, land the shared edit first, or carry on, and a
/// refused edit would only stall it. The hook never claims a lease either:
/// the point is to surface what the agent did not anticipate.
///
/// "Changing" means now: each other live session's worktree is compared with
/// its base for the path at the moment of the edit, so a change committed
/// since the last lease refresh is reported and a reverted one is not. An
/// explicit claim is reported either way. This session's own leases are not
/// refreshed: the note is about other sessions, and the next broker command
/// records this edit for them.
///
/// Fires once per (path, other session, other session's change to the
/// path), so an agent editing the same file repeatedly hears it once, and
/// again only when the other session's change moves.
pub(super) fn on_pre_tool_use(
    broker: &mut Broker,
    session: Option<&Session>,
    targets: &[std::path::PathBuf],
) -> HookOutcome {
    let Some(session) = session else {
        return HookOutcome::Silent;
    };
    record_hook_activity(broker.main_root(), session.id);
    let mut relatives: Vec<String> = targets
        .iter()
        .filter_map(|target| repo_relative(target, &session.worktree_path, broker.main_root()))
        .collect();
    relatives.sort();
    relatives.dedup();
    if relatives.is_empty() {
        // Outside every checkout we know: nothing to coordinate on.
        return HookOutcome::Silent;
    }

    // The other sessions an edit can collide with. Read from the session
    // table, not from the lease table: implicit leases are only as fresh as
    // the last broker command that refreshed them, and an agent that commits
    // and pushes without running one would otherwise be invisible here.
    let peers: Vec<Session> = broker
        .store_ref()
        .live_sessions()
        .unwrap_or_default()
        .into_iter()
        .filter(|other| {
            other.id != session.id
                && matches!(
                    other.status,
                    crate::SessionStatus::Active | crate::SessionStatus::Idle
                )
        })
        .collect();
    if peers.is_empty() {
        return HookOutcome::Silent;
    }
    let leases = broker.store_ref().active_leases().unwrap_or_default();
    let mut seen = SeenState::load(broker.main_root(), session.id);
    let mut cache = ChangeCache::load(broker.main_root(), session.id);
    let mut notes = Vec::new();
    let mut diff_requests = Vec::new();
    for relative in &relatives {
        if notes.len() >= MAX_PEER_NOTES {
            break;
        }
        let mut candidates: Vec<Candidate<'_>> = peers
            .iter()
            .map(|other| Candidate::new(other, relative, &leases))
            .collect();
        // Decide "already told?" from the other worktree's copy of the file
        // (modification time and size, no process), and run Git only for a
        // state this agent has not heard about. A file the other session
        // merely touched is asked about again; that errs towards telling,
        // never towards silence.
        candidates.retain(|candidate| !seen.contains(&candidate.seen_key(relative)));
        resolve_current_changes(&mut candidates, relative, &mut cache);
        for candidate in candidates {
            if notes.len() >= MAX_PEER_NOTES {
                break;
            }
            if !candidate.announce() {
                continue;
            }
            if !seen.first_time(&candidate.seen_key(relative)) {
                continue;
            }
            let other = candidate.session;
            diff_requests.push(crate::overlap_diff::HolderRequest::new(
                other,
                candidate.claimed.is_some(),
                vec![relative.clone()],
            ));
            let change = describe_change(
                other,
                relative,
                candidate.claimed.as_deref(),
                candidate.diff.as_deref(),
            );
            let verdict = crate::overlap_pairs::cached_conflicting_paths(
                broker.store_ref(),
                session.id,
                other.id,
            );
            let peer = PeerSession {
                id: other.id,
                short_name: other.short_name.as_deref(),
                task: other.task.as_deref(),
            };
            notes.push(render_peer_note(
                session.id,
                &peer,
                relative,
                &change,
                verdict.as_deref(),
            ));
        }
    }
    let impact = peer_impact_notes(broker, session, &relatives, &peers, &leases, &mut seen);
    if !notes.is_empty() && crate::overlap_diff::enabled(broker.main_root()) {
        // One budget for the whole tool call, read together: an edit is waiting.
        let reports = crate::overlap_diff::read_all(
            broker.main_root(),
            diff_requests,
            crate::overlap_diff::HOOK_BUDGET,
        );
        for (note, mut report) in notes.iter_mut().zip(reports) {
            crate::overlap_diff::mark_shown(&mut report, &mut seen);
            note.push('\n');
            note.push_str(&crate::overlap_diff::render(&report, "  "));
        }
    }
    notes.extend(impact);
    seen.save();
    cache.save();
    if notes.is_empty() {
        return HookOutcome::Silent;
    }
    HookOutcome::Context(notes.join("\n"))
}

/// Files these edits depend on that another live session is changing, from the
/// code graph. Free on a repository with no graph, and silent on one it cannot
/// trust: see [`crate::peer_impact`]. Once per change, like the notes above.
pub(super) fn peer_impact_notes(
    broker: &Broker,
    session: &Session,
    relatives: &[String],
    peers: &[Session],
    leases: &[crate::Lease],
    seen: &mut SeenState,
) -> Vec<String> {
    use crate::{overlap_diff, peer_impact};
    let main_root = broker.main_root();
    if !peer_impact::enabled(main_root) {
        return Vec::new();
    }
    let changed: Vec<peer_impact::Peer> = peers
        .iter()
        .map(|peer| {
            let files = leases
                .iter()
                .filter(|lease| {
                    lease.session_id == peer.id && lease.kind == crate::LeaseKind::Implicit
                })
                .map(|lease| lease.path.clone())
                .collect();
            peer_impact::Peer::new(peer, files)
        })
        .collect();
    let my_base = session
        .diff_base
        .as_deref()
        .or(session.adoption_base.as_deref());
    let mut notes = Vec::new();
    for relative in relatives {
        let deadline = std::time::Instant::now() + overlap_diff::HOOK_BUDGET;
        for finding in peer_impact::find(main_root, relative, my_base, &changed, deadline) {
            let Some(peer) = peers.iter().find(|peer| peer.id == finding.session_id) else {
                continue;
            };
            let mut hunks = overlap_diff::read_all(
                main_root,
                vec![peer_impact::hunk_request(peer, &finding)],
                overlap_diff::HOOK_BUDGET,
            );
            let mut hunk = hunks.pop();
            let digest_key = format!(
                "peer-impact|{}|{}|{}",
                finding.session_id, finding.changed_file, finding.path
            );
            if let Some(hunk) = hunk.as_mut() {
                overlap_diff::mark_shown(hunk, seen);
                if hunk.state == overlap_diff::OverlapChangesState::AlreadyShown {
                    continue;
                }
            } else if !seen.first_time(&digest_key) {
                continue;
            }
            notes.push(peer_impact::render(&finding, hunk.as_ref()));
        }
    }
    notes
}

/// At most this many other sessions are described per tool call. A file
/// four sessions are editing at once is already the message.
const MAX_PEER_NOTES: usize = 2;
