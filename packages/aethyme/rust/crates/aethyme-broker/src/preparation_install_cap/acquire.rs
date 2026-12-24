//! Acquiring an install slot.

use super::*;

#[derive(Debug)]
pub(crate) enum InstallSlotError {
    Cache(HostResourceError),
    Refused(InstallSlotRefusal),
}

/// Wait in arrival order, up to `wait`, for one install slot. `parent_slot`
/// is the inherited [`PARENT_SLOT_ENV`]: while that lease is active, this
/// preparation runs under it and takes no slot. A `known_short` preparation
/// first tries the short lane (see [`lane`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn acquire_install_slot(
    resource_db_path: &Path,
    host_state: Option<&Path>,
    repository: &str,
    session_id: i64,
    worktree: &Path,
    wait: Duration,
    parent_slot: Option<&str>,
    known_short: bool,
    mut renew_cache: impl FnMut() -> Result<(), HostResourceError>,
) -> Result<(InstallSlot, InstallSlotReport), InstallSlotError> {
    let started = Instant::now();
    let refusal = |reason: String, timed_out: bool, holders: usize, limit: u32| {
        InstallSlotError::Refused(InstallSlotRefusal {
            limit,
            holders,
            waited_ms: elapsed_ms(started),
            timed_out,
            reason,
        })
    };
    let mut cache_lost = false;
    let mut coordinator = HostResourceCoordinator::open_waiting(resource_db_path, wait, || {
        renew_cache().inspect_err(|_| cache_lost = true)
    })
    .map_err(|error| {
        if cache_lost {
            return InstallSlotError::Cache(error);
        }
        refusal(
            format!("cannot open the host resource database: {error}"),
            error.is_busy(),
            0,
            0,
        )
    })?;
    if let Some((parent, lane)) =
        parent_slot.and_then(|parent| Some((parent, active_install_lease(&coordinator, parent)?)))
    {
        crate::phase_telemetry::add("install_slot_parent_reused", Duration::ZERO);
        let limit = match lane {
            InstallLane::Ordinary => active_pool_limit(&coordinator).unwrap_or(0),
            InstallLane::Short => lane::SHORT_INSTALL_LIMIT,
        };
        return Ok((
            InstallSlot {
                coordinator: None,
                grant: None,
                request: None,
                warned: false,
            },
            InstallSlotReport {
                limit,
                limit_source: InstallCapSource::ParentSlot,
                lane,
                wait_ms: 0,
                other_holders: install_holders(
                    &coordinator,
                    Some(parent),
                    &[InstallLane::Ordinary, InstallLane::Short],
                ),
                configuration_warning: None,
                renewal_failures: 0,
            },
        ));
    }
    if known_short
        && let Some(admitted) =
            lane::try_short_lane(resource_db_path, repository, session_id, worktree)
    {
        return Ok(admitted);
    }
    let (configured, file_warning) = configured_limit(host_state);
    let facts = HostFacts::observe();
    let persisted = read_persisted_default(host_state);
    // Another process may start or stop holding the pool between choosing a
    // limit and asking for it; a mismatch is then re-planned once.
    let mut attempts = 0;
    loop {
        attempts += 1;
        let choice = choose_limit(
            configured,
            active_pool_limit(&coordinator),
            persisted,
            facts,
        );
        if let (Some(persist), Some(host_state)) = (choice.persist, host_state) {
            crate::warn_unrecorded(
                "persist the default preparation install limit",
                write_persisted_default(host_state, &persist),
            );
        }
        let warning = file_warning.clone().or(choice.warning.clone());
        if let Some(warning) = &warning {
            eprintln!("warning: aethyme install limit {}: {warning}", choice.limit);
        }
        let request = install_slot_request(repository, session_id, worktree, choice.limit);
        let mut announced = false;
        let limit = choice.limit;
        let mut cache_failed = false;
        let result = coordinator.acquire_with_wait_checked(
            &request,
            wait.saturating_sub(started.elapsed()),
            |message| {
                if !announced {
                    announced = true;
                    eprintln!(
                        "preparation: waiting for one of {limit} host install slot(s): {message}"
                    );
                }
                renew_cache().inspect_err(|_| cache_failed = true)
            },
        );
        match result {
            Err(error) if cache_failed => {
                crate::phase_telemetry::add("install_slot_wait", started.elapsed());
                return Err(InstallSlotError::Cache(error));
            }
            Ok(grant) => {
                crate::phase_telemetry::add("install_slot_wait", started.elapsed());
                crate::phase_telemetry::add("install_slot_admitted", Duration::ZERO);
                let other_holders = install_holders(
                    &coordinator,
                    Some(&grant.lease.lease_id),
                    &[InstallLane::Ordinary, InstallLane::Short],
                );
                return Ok((
                    InstallSlot {
                        coordinator: Some(coordinator),
                        grant: Some(grant),
                        request: Some(InstallSlotRequest {
                            repository: repository.to_owned(),
                            session_id,
                            worktree: worktree.to_path_buf(),
                            limit,
                            lane: InstallLane::Ordinary,
                        }),
                        warned: false,
                    },
                    InstallSlotReport {
                        limit,
                        limit_source: choice.source,
                        lane: InstallLane::Ordinary,
                        wait_ms: elapsed_ms(started),
                        other_holders,
                        configuration_warning: warning,
                        renewal_failures: 0,
                    },
                ));
            }
            Err(HostResourceError::Conflict { conflicts, .. })
                if attempts < 2
                    && conflicts
                        .iter()
                        .any(|conflict| conflict.code == "capacity_policy_mismatch") =>
            {
                crate::phase_telemetry::add("install_slot_limit_replanned", Duration::ZERO);
            }
            Err(error) => {
                crate::phase_telemetry::add("install_slot_wait", started.elapsed());
                // The ordinary pool's holders: what the limit counts.
                let holders = install_holders(&coordinator, None, &[InstallLane::Ordinary]);
                let timed_out = matches!(&error, HostResourceError::Conflict { conflicts, .. }
                    if conflicts.iter().all(|conflict| conflict.code == "resource_contention"));
                crate::phase_telemetry::add(
                    if timed_out {
                        "install_slot_timed_out"
                    } else {
                        "install_slot_refused"
                    },
                    Duration::ZERO,
                );
                return Err(refusal(error.to_string(), timed_out, holders, limit));
            }
        }
    }
}

pub(super) fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}
