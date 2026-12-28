//! The wait itself: what settles it, and what it reports meanwhile.

use super::*;

/// The outcome's name, its exit code and the requests it was read from.
type WaitOutcome = (
    &'static str,
    u8,
    Vec<crate::lease_requests::LeaseReleaseRequest>,
);

pub(super) fn wait_for_release(
    broker: &mut crate::Broker,
    session: i64,
    path: &str,
    timeout: std::time::Duration,
) -> Result<WaitOutcome, UsageError> {
    let started = std::time::Instant::now();
    let progress_interval = std::time::Duration::from_secs(2);
    let mut next_progress = progress_interval;
    // Listed by `broker status` from the first progress line until the
    // wait ends, however it ends.
    let mut registration: Option<crate::waiters::WaitRegistration> = None;
    let outcome = loop {
        broker.grant_stale_lease_requests()?;
        let mine: Vec<_> = broker
            .lease_release_requests()?
            .into_iter()
            .filter(|request| request.requester_session_id == session && request.path == *path)
            .collect();
        let held: Vec<_> = broker
            .store()
            .active_leases()?
            .into_iter()
            .filter(|lease| {
                lease.session_id != session && crate::leases::paths_overlap(path, &lease.path)
            })
            .collect();
        if let Some((outcome, code)) = settled_outcome(&mine, &held) {
            break (outcome, code, mine);
        }
        let elapsed = started.elapsed();
        if elapsed >= next_progress {
            announce_waiting(
                broker.main_root(),
                session,
                path,
                &held,
                elapsed,
                &mut registration,
            );
            next_progress = elapsed + progress_interval;
        }
        if elapsed >= timeout {
            break ("timeout", crate::exit_status::LEASE_WAIT_TIMED_OUT, mine);
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    };
    drop(registration);
    Ok(outcome)
}

fn settled_outcome(
    mine: &[crate::lease_requests::LeaseReleaseRequest],
    held: &[crate::Lease],
) -> Option<(&'static str, u8)> {
    // Only each holder's latest request counts: an outcome a newer
    // request superseded no longer answers the wait.
    let latest_is = |state| {
        mine.iter().any(|request| {
            request.state == state
                && !mine.iter().any(|newer| {
                    newer.holder_session_id == request.holder_session_id
                        && newer.request_id > request.request_id
                })
        })
    };
    if held.is_empty() {
        if latest_is(crate::lease_requests::RequestState::Granted) {
            return Some(("granted", crate::exit_status::LEASE_WAIT_GRANTED));
        }
        return Some(("released", crate::exit_status::SUCCESS));
    }
    if latest_is(crate::lease_requests::RequestState::Declined) {
        return Some(("declined", crate::exit_status::LEASE_WAIT_DECLINED));
    }
    if latest_is(crate::lease_requests::RequestState::Cancelled) {
        return Some(("cancelled", crate::exit_status::LEASE_WAIT_CANCELLED));
    }
    None
}

fn announce_waiting(
    main_root: &std::path::Path,
    session: i64,
    path: &str,
    held: &[crate::Lease],
    elapsed: std::time::Duration,
    registration: &mut Option<crate::waiters::WaitRegistration>,
) {
    let mut holders = Vec::with_capacity(held.len());
    for lease in held {
        let holder = format!(
            "holder session {} owns {} (lease age {})",
            lease.session_id,
            lease.path,
            crate::operations::humanize_duration(
                now_ms().saturating_sub(lease.created_at).max(0) as u64 / 1_000
            ),
        );
        eprintln!(
            "[coordination] still waiting for lease {path}: {holder}; waited {}",
            crate::operations::humanize_duration(elapsed.as_secs())
        );
        holders.push(holder);
    }
    let holders = holders.join("; ");
    match registration.as_mut() {
        Some(registration) => registration.update_holder(&holders),
        None => {
            *registration = Some(crate::waiters::WaitRegistration::start(
                main_root,
                Some(session),
                crate::waiters::WAIT_LEASE,
                path,
                &holders,
            ));
        }
    }
}
