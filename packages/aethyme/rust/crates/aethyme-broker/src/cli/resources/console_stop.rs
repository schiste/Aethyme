//! `console stop`.

use super::*;

/// `console` resolves the repository from the current directory rather than
/// from a session id: an operator starting a dev server is not necessarily in
/// a broker session, and requiring one would put coordination behind exactly
/// the step people skip.
pub(in super::super) fn console_context() -> Result<
    (
        crate::ConsoleConfig,
        String,
        crate::GitRepo,
        PathBuf,
        PathBuf,
    ),
    UsageError,
> {
    let cwd = std::env::current_dir().map_err(|error| UsageError::Message(error.to_string()))?;
    let repo = crate::GitRepo::discover(&cwd).map_err(|error| {
        UsageError::Message(format!("console requires a git checkout: {error}"))
    })?;
    let worktree_root = repo.root().to_path_buf();
    let main_root = repo
        .main_root()
        .map_err(|error| UsageError::Message(error.to_string()))?;
    // The same key gates use, so one repository keeps one key across gate
    // leases and console leases alike. The main-checkout anchoring this call
    // site used to do by hand now lives in `git_origin_fingerprint` itself
    // (#170), so every caller gets it.
    let repository = crate::gates::git_origin_fingerprint(&repo);
    let config = crate::ConsoleConfig::load(&main_root);
    Ok((config, repository, repo, main_root, worktree_root))
}

pub(super) fn console_stop_command(lease_id: &str) -> String {
    format!("aethyme broker advanced console stop {lease_id}")
}

/// Why `console stop` declined to signal a console's holder.
pub(super) fn console_stop_refusal(
    lease: &crate::HostResourceLease,
    health: &crate::ConsoleHealth,
    force: bool,
    identity: crate::console::ConsoleHolderIdentity,
) -> Option<String> {
    let Some(pid) = lease.holder_pid else {
        return Some("the lease recorded no holder process, so there is nothing to signal".into());
    };
    if health.holder_alive == Some(false) {
        return Some(format!(
            "holder pid {pid} is already gone; reclaim the lease with `aethyme broker gc reap`"
        ));
    }
    // An expired lease means nobody renewed it, so the live pid is not
    // proven to be the supervisor any more: never signal on that evidence.
    if lease.state != crate::HostLeaseState::Active {
        return Some(format!(
            "lease is {} and holder pid {pid} is not proven to be its supervisor; inspect it with `ps -p {pid}` before acting",
            lease.state.as_str()
        ));
    }
    match identity {
        crate::console::ConsoleHolderIdentity::Proven => {}
        crate::console::ConsoleHolderIdentity::Replaced => {
            return Some(format!(
                "pid {pid} started after the lease was granted, so it is not the console's supervisor"
            ));
        }
        crate::console::ConsoleHolderIdentity::Unproven => {
            return Some(format!(
                "cannot prove pid {pid} is the console's supervisor (its start time is unavailable on this host); inspect it with `ps -p {pid}` before acting"
            ));
        }
    }
    // Without a verified marker nothing ties this lease to a checkout, so
    // there is no ownership to act on, forced or not.
    if health.checkout == crate::ConsoleCheckoutStatus::Unknown {
        return Some(
            "no verified console marker ties this lease to a checkout, so ownership is unproven"
                .into(),
        );
    }
    if !health.is_stale() && !force {
        return Some(format!(
            "console is not stale (checkout {}, supervisor alive); pass --force to stop a live console",
            health.checkout.as_str()
        ));
    }
    None
}

/// `console stop <lease-id>`: ask a console's supervisor to shut down.
///
/// SIGTERM goes to the supervising `console run`, never to the server
/// directly: the supervisor forwards it to the server's process group,
/// releases the lease, and removes the marker, so one signal retires all
/// three records (#374).
pub(super) fn stop_console(parsed: &Parsed, repository: &str) -> Result<(), UsageError> {
    let Some(target) = parsed.positional.get(1) else {
        return Err(UsageError::Message(
            "console stop requires <lease-id>; `aethyme broker advanced console status` lists them"
                .into(),
        ));
    };
    let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
    let leases = crate::console_leases(&coordinator.list(false)?, repository);
    let lease = match leases.iter().find(|lease| &lease.lease_id == target) {
        Some(lease) => lease,
        None => {
            let candidates: Vec<_> = if target.len() >= 8 {
                leases
                    .iter()
                    .filter(|lease| lease.lease_id.starts_with(target.as_str()))
                    .collect()
            } else {
                Vec::new()
            };
            match candidates.as_slice() {
                [lease] => *lease,
                [] => {
                    return Err(UsageError::Message(format!(
                        "no console lease {target:?} for this repository (prefixes need at least 8 characters)"
                    )));
                }
                _ => {
                    return Err(UsageError::Message(format!(
                        "console lease prefix {target:?} is ambiguous; give more characters"
                    )));
                }
            }
        }
    };
    let markers = crate::read_console_markers()?;
    let marker = crate::console_marker_for_lease(&markers, lease);
    let health = crate::console_health(lease, marker);
    let identity = crate::console::console_holder_identity(lease);
    let refusal = console_stop_refusal(lease, &health, parsed.force, identity);
    let port = crate::console_port(lease);
    let wait = parsed
        .wait
        .as_deref()
        .map(parse_resource_duration)
        .transpose()?
        .unwrap_or(std::time::Duration::from_secs(10));

    let outcome = if let Some(reason) = &refusal {
        ("refused", Some(reason.clone()))
    } else if parsed.dry_run {
        ("would_signal", None)
    } else {
        let pid = lease.holder_pid.expect("refusal covers a missing holder");
        // SAFETY: kill(2) with a positive pid and SIGTERM has no memory
        // effects; the pid was checked live, active, and proven to be the
        // holder the lease was granted to above.
        if unsafe { libc::kill(pid as i32, libc::SIGTERM) } != 0 {
            let error = std::io::Error::last_os_error();
            (
                "signal_failed",
                Some(format!("SIGTERM to pid {pid}: {error}")),
            )
        } else {
            let deadline = std::time::Instant::now() + wait;
            let released = loop {
                let still_held = crate::HostResourceCoordinator::open_read_only_default()?
                    .list(false)?
                    .iter()
                    .any(|candidate| candidate.lease_id == lease.lease_id);
                if !still_held {
                    break true;
                }
                if std::time::Instant::now() >= deadline {
                    break false;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            };
            if released {
                ("stopped", None)
            } else {
                (
                    "signalled_not_released",
                    Some(format!(
                        "pid {pid} has not released the lease after {}ms; re-check with `aethyme broker advanced console status`",
                        wait.as_millis()
                    )),
                )
            }
        }
    };
    if parsed.json {
        out!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "lease_id": lease.lease_id,
                "port": port,
                "holder_pid": lease.holder_pid,
                "worktree": marker.map(|record| record.marker.worktree.clone()),
                "health": health,
                "holder_identity": identity,
                "outcome": outcome.0,
                "reason": outcome.1,
            }))?
        );
    } else {
        out!(
            "Console {} port {} pid {} worktree {} (checkout {})",
            &lease.lease_id[..12.min(lease.lease_id.len())],
            port.unwrap_or("-"),
            lease
                .holder_pid
                .map_or_else(|| "-".into(), |pid| pid.to_string()),
            marker.map_or("unknown", |record| record.marker.worktree.as_str()),
            health.checkout.as_str(),
        );
        match outcome {
            ("would_signal", _) => out!("Dry run: would send SIGTERM to the supervisor."),
            ("stopped", _) => out!("Stopped: the supervisor released the lease."),
            (state, reason) => out!("{state}: {}", reason.unwrap_or_default()),
        }
    }
    if matches!(outcome.0, "stopped" | "would_signal") {
        Ok(())
    } else {
        Err(UsageError::SilentExit(1))
    }
}
