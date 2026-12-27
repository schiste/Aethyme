//! What stands between the checkout and the next commit.

use super::*;

pub(super) fn overlap_message(blocking: &[String]) -> String {
    let total = blocking.len();
    let named = blocking
        .iter()
        .take(BLOCKING_PATH_LIMIT)
        .cloned()
        .collect::<Vec<_>>();
    let more = total.saturating_sub(named.len());
    format!(
        "{total} locally changed path(s) would be changed by the update: {}{}",
        named.join(", "),
        if more > 0 {
            format!(" (and {more} more)")
        } else {
            String::new()
        }
    )
}

pub(super) fn local_changes(checkout: &GitRepo) -> Result<LocalChanges, ()> {
    let tracked = checkout.locally_changed_tracked_paths().map_err(|_| ())?;
    let untracked = checkout.untracked_paths_readonly().map_err(|_| ())?;
    let broker_paths_ignored = tracked
        .iter()
        .chain(untracked.iter())
        .filter(|path| is_broker_owned_path(path))
        .count() as u64;
    let count = (tracked.len() + untracked.len()) as u64 - broker_paths_ignored;
    Ok(LocalChanges {
        tracked,
        untracked,
        count,
        broker_paths_ignored,
    })
}

/// The next fast-forward target from `from` toward `to` whose change set
/// has at most `max_paths` paths (at least one commit), and that change set.
/// A jump that fits moves in one step; a larger one advances along `to`'s
/// first-parent line, so each step's tree update stays bounded and is
/// journaled on its own.
pub(super) fn plan_step(
    checkout: &GitRepo,
    from: &str,
    to: &str,
    max_paths: usize,
) -> Result<(String, Vec<(u8, String)>), ()> {
    let changed = |target: &str| {
        checkout
            .changed_between_with_status(from, target)
            .map_err(|_| ())
    };
    let whole = changed(to)?;
    if whole.len() <= max_paths {
        return Ok((to.to_string(), whole));
    }
    let chain = checkout.fast_forward_steps(from, to).map_err(|_| ())?;
    let Some(first) = chain.first() else {
        return Ok((to.to_string(), whole));
    };
    let mut best = 0usize;
    let mut best_changes = changed(first)?;
    if best_changes.len() > max_paths {
        return Ok((first.clone(), best_changes));
    }
    let (mut low, mut high) = (1usize, chain.len().saturating_sub(1));
    while low <= high {
        let middle = low + (high - low) / 2;
        let candidate = changed(&chain[middle])?;
        if candidate.len() <= max_paths {
            best = middle;
            best_changes = candidate;
            low = middle + 1;
        } else {
            high = middle - 1;
        }
    }
    Ok((chain[best].clone(), best_changes))
}
