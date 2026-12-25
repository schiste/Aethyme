//! Claiming the in-flight marker or waiting for its holder.

use super::*;

/// The whole-root plan marker of `root`, if one names a live process.
pub fn in_flight_holder(
    root: &Path,
    alive: &dyn Fn(&InFlightPlan) -> bool,
) -> Option<InFlightPlan> {
    let holder = read_in_flight(&root.join(RECLAIM_IN_FLIGHT_FILENAME))?;
    alive(&holder).then_some(holder)
}

/// Claim the marker that says a whole-root plan of `root` is running.
///
/// Publication is a hard link of a fully written file, so a reader never sees
/// a half-written marker and two claimants cannot both win. A marker naming a
/// process that is gone (or whose pid was reused, or that cannot be parsed)
/// is stale: it is removed (see [`remove_stale_marker`]) and the claim
/// retried once. Two plans that both find the same stale marker can at worst
/// both measure, which costs time and never correctness -- sizes authorize
/// nothing.
pub fn claim_in_flight(
    root: &Path,
    me: InFlightPlan,
    alive: &dyn Fn(&InFlightPlan) -> bool,
) -> io::Result<InFlightClaim> {
    let path = root.join(RECLAIM_IN_FLIGHT_FILENAME);
    let bytes = serde_json::to_vec(&me).map_err(io::Error::other)?;
    for attempt in 0..2_u8 {
        let published = crate::atomic_file::write_synced_if_absent_named(
            &path,
            RECLAIM_TEMPORARY_PREFIX,
            RECLAIM_PLAN_FILENAME_SUFFIX,
            &bytes,
        )?;
        if published {
            return Ok(InFlightClaim::Claimed(InFlightGuard { path, holder: me }));
        }
        let observed = std::fs::read(&path).ok();
        let holder = observed
            .as_deref()
            .and_then(|observed| serde_json::from_slice::<InFlightPlan>(observed).ok());
        if let Some(holder) = holder.filter(alive) {
            return Ok(InFlightClaim::HeldBy(holder));
        }
        // Stale, unless it is not a regular file this code wrote.
        match ensure_regular_snapshot(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        }
        let aside = root.join(format!(
            "{RECLAIM_STALE_MARKER_PREFIX}{}-{}-{attempt}{RECLAIM_PLAN_FILENAME_SUFFIX}",
            me.pid,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos())
        ));
        remove_stale_marker(&path, &aside, observed.as_deref())?;
    }
    match read_in_flight(&path) {
        Some(holder) => Ok(InFlightClaim::HeldBy(holder)),
        None => Err(io::Error::other(
            "the whole-root reclaim plan marker kept changing while it was claimed",
        )),
    }
}

/// Wait, within `expired`, for another plan's marker to go away. Returns
/// whether it did. `pause` is called between checks; tests inject one that
/// changes the world instead of sleeping.
pub fn wait_for_in_flight(
    root: &Path,
    alive: &dyn Fn(&InFlightPlan) -> bool,
    expired: &mut dyn FnMut() -> bool,
    pause: &mut dyn FnMut(),
) -> bool {
    loop {
        if in_flight_holder(root, alive).is_none() {
            return true;
        }
        if expired() {
            return false;
        }
        pause();
    }
}
