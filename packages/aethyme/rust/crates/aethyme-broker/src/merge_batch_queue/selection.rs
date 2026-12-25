//! Choosing members whose paths do not overlap.

use super::*;

pub(super) fn select_members<'a>(
    leader: &'a Waiter,
    coordinator: &'a Waiter,
    waiters: impl Iterator<Item = &'a Waiter>,
) -> Vec<Waiter> {
    let mut selected = BTreeSet::from([leader.ticket.as_str()]);
    let mut heads = BTreeSet::from([leader.member.head.as_str()]);
    let mut paths = leader
        .paths
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    if coordinator != leader {
        if !paths_are_disjoint(&paths, &coordinator.paths)
            || !heads.insert(&coordinator.member.head)
        {
            return Vec::new();
        }
        selected.insert(coordinator.ticket.as_str());
        paths.extend(coordinator.paths.iter().map(String::as_str));
    }
    let waiters = waiters.collect::<Vec<_>>();
    for other in &waiters {
        if selected.len() == MAX_BATCH_MEMBERS {
            break;
        }
        if !heads.contains(other.member.head.as_str()) && paths_are_disjoint(&paths, &other.paths) {
            selected.insert(other.ticket.as_str());
            heads.insert(other.member.head.as_str());
            paths.extend(other.paths.iter().map(String::as_str));
        }
    }
    waiters
        .into_iter()
        .filter(|waiter| selected.contains(waiter.ticket.as_str()))
        .cloned()
        .collect()
}

fn paths_are_disjoint(occupied: &BTreeSet<&str>, paths: &[String]) -> bool {
    paths.iter().all(|path| {
        // File/directory replacement is overlap even when the names differ.
        if occupied.contains(path.as_str())
            || path
                .match_indices('/')
                .any(|(offset, _)| occupied.contains(&path[..offset]))
        {
            return false;
        }
        let descendant = format!("{path}/");
        !occupied
            .range(descendant.as_str()..)
            .next()
            .is_some_and(|other| other.starts_with(&descendant))
    })
}
