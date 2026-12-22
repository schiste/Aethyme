//! `broker resources` and `console`: host resource leases and the shared console.

use super::*;

pub(super) const HOST_RESOURCE_INPUT_MAX_BYTES: u64 = 1024 * 1024;

// Progress is advisory: a disconnected caller must not terminate the
// supervisor while its child still owns resources.
fn write_resource_run_event(
    mut writer: impl std::io::Write,
    json: bool,
    request_id: &str,
    message: &str,
) {
    let result = if json {
        writeln!(
            writer,
            "{}",
            serde_json::json!({
                "type": "resource_run_event",
                "request_id": request_id,
                "message": message,
            })
        )
    } else {
        writeln!(writer, "resource run: {message}")
    };
    // Progress is best-effort; the supervisor must keep protecting its child.
    result.unwrap_or(());
}

fn record_resource_run_phase(
    phase_timings_ms: &mut std::collections::BTreeMap<String, u128>,
    phase: &'static str,
    duration_ms: u128,
) {
    phase_timings_ms.insert(phase.to_string(), duration_ms);
    super::telemetry::set_command_metric_details(serde_json::json!({
        "phase_timings_ms": phase_timings_ms,
    }));
}

#[derive(serde::Serialize)]
struct TimedResourceRunReport<'a> {
    #[serde(flatten)]
    report: &'a crate::HostResourceRunReport,
    phase_timings_ms: &'a std::collections::BTreeMap<String, u128>,
}

fn serialize_timed_resource_run_report(
    report: &crate::HostResourceRunReport,
    phase_timings_ms: &std::collections::BTreeMap<String, u128>,
) -> Result<String, serde_json::Error> {
    serde_json::to_string(&TimedResourceRunReport {
        report,
        phase_timings_ms,
    })
}

fn format_phase_timings_ms(phase_timings_ms: &std::collections::BTreeMap<String, u128>) -> String {
    phase_timings_ms
        .iter()
        .map(|(phase, duration_ms)| format!("{phase}={duration_ms}"))
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn read_resource_json<T: serde::de::DeserializeOwned>(
    path: &std::path::Path,
) -> Result<T, UsageError> {
    read_resource_json_with_hook(path, || {})
}

fn read_resource_json_with_hook<T: serde::de::DeserializeOwned>(
    path: &std::path::Path,
    after_open: impl FnOnce(),
) -> Result<T, UsageError> {
    use std::io::Read as _;

    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        // Inspect the reparse point itself rather than following it.
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    #[cfg(not(any(unix, windows)))]
    return Err(UsageError::Message(
        "resource input verification is unsupported on this platform".into(),
    ));

    let file = options.open(path).map_err(|error| {
        UsageError::Message(format!(
            "cannot open resource input {}: {error}",
            path.display()
        ))
    })?;
    let before = file.metadata().map_err(|error| {
        UsageError::Message(format!("cannot inspect {}: {error}", path.display()))
    })?;
    #[cfg(windows)]
    let reparse_point = {
        use std::os::windows::fs::MetadataExt as _;
        before.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
    };
    #[cfg(not(windows))]
    let reparse_point = false;
    if !before.is_file() || reparse_point {
        return Err(UsageError::Message(format!(
            "resource input must be a regular, non-symlink file: {}",
            path.display()
        )));
    }
    if before.len() > HOST_RESOURCE_INPUT_MAX_BYTES {
        return Err(UsageError::Message(format!(
            "resource input exceeds {HOST_RESOURCE_INPUT_MAX_BYTES} bytes"
        )));
    }
    after_open();
    let mut bytes = Vec::new();
    (&file)
        .take(HOST_RESOURCE_INPUT_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| UsageError::Message(format!("cannot read {}: {error}", path.display())))?;
    if bytes.len() as u64 > HOST_RESOURCE_INPUT_MAX_BYTES {
        return Err(UsageError::Message(format!(
            "resource input exceeds {HOST_RESOURCE_INPUT_MAX_BYTES} bytes"
        )));
    }
    let after = file.metadata().map_err(|error| {
        UsageError::Message(format!("cannot recheck {}: {error}", path.display()))
    })?;
    let stable = before.len() == after.len()
        && bytes.len() as u64 == before.len()
        && before
            .modified()
            .ok()
            .zip(after.modified().ok())
            .is_some_and(|(before, after)| before == after);
    #[cfg(unix)]
    let stable = {
        use std::os::unix::fs::MetadataExt as _;
        stable && before.ctime() == after.ctime() && before.ctime_nsec() == after.ctime_nsec()
    };
    if !stable {
        return Err(UsageError::Message(format!(
            "resource input changed while reading {}",
            path.display()
        )));
    }
    serde_json::from_slice(&bytes).map_err(|error| {
        UsageError::Message(format!("invalid JSON in {}: {error}", path.display()))
    })
}

pub(super) fn parse_resource_duration(value: &str) -> Result<std::time::Duration, UsageError> {
    let (digits, multiplier) = if let Some(value) = value.strip_suffix("ms") {
        (value, 1_u64)
    } else if let Some(value) = value.strip_suffix('s') {
        (value, 1_000)
    } else if let Some(value) = value.strip_suffix('m') {
        (value, 60_000)
    } else if let Some(value) = value.strip_suffix('h') {
        (value, 3_600_000)
    } else {
        return Err(UsageError::Message(
            "duration must use ms, s, m, or h (for example 30m)".into(),
        ));
    };
    let amount = digits.parse::<u64>().map_err(|_| {
        UsageError::Message("duration must be a non-negative integer plus ms, s, m, or h".into())
    })?;
    let millis = amount
        .checked_mul(multiplier)
        .ok_or_else(|| UsageError::Message("duration is too large".into()))?;
    Ok(std::time::Duration::from_millis(millis))
}

pub(super) fn write_private_grant(
    path: &std::path::Path,
    grant: &crate::HostResourceGrant,
) -> Result<(), UsageError> {
    use std::io::Write as _;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;

    if path.exists() {
        return Err(UsageError::Message(format!(
            "refusing to overwrite existing grant file {}",
            path.display()
        )));
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    if !parent.is_dir() {
        return Err(UsageError::Message(format!(
            "grant parent directory does not exist: {}",
            parent.display()
        )));
    }
    let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(|error| {
        UsageError::Message(format!(
            "cannot create private grant beside {}: {error}",
            path.display()
        ))
    })?;
    #[cfg(unix)]
    temporary
        .as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o600))
        .map_err(|error| UsageError::Message(format!("cannot protect grant file: {error}")))?;
    serde_json::to_writer_pretty(&mut temporary, grant)?;
    temporary
        .write_all(b"\n")
        .map_err(|error| UsageError::Message(format!("cannot finish private grant: {error}")))?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|error| UsageError::Message(format!("cannot sync private grant: {error}")))?;
    temporary.persist_noclobber(path).map_err(|error| {
        UsageError::Message(format!(
            "cannot publish private grant {}: {}",
            path.display(),
            error.error
        ))
    })?;
    Ok(())
}

#[derive(serde::Serialize)]
pub(super) struct ResourceAcquireFailure<'a> {
    code: &'a str,
    request_id: &'a str,
    retryable: bool,
    waited_ms: u128,
    conflicts: &'a [crate::HostResourceConflict],
    /// Arrival-order standing at refusal; absent when no queue was read.
    #[serde(skip_serializing_if = "Option::is_none")]
    queue: Option<&'a crate::HostResourceQueueReport>,
}

/// Attach the acquisition's queue evidence to the command metric, alongside
/// any phase timings already recorded.
fn record_resource_wait_metric(
    stats: Option<&crate::HostResourceWaitStats>,
    phase_timings_ms: Option<&std::collections::BTreeMap<String, u128>>,
) {
    let mut details = serde_json::Map::new();
    if let Some(phase_timings_ms) = phase_timings_ms {
        details.insert(
            "phase_timings_ms".into(),
            serde_json::json!(phase_timings_ms),
        );
    }
    if let Some(stats) = stats {
        details.insert(
            "resource_queue".into(),
            serde_json::json!({
                "waited_ms": stats.waited_ms,
                "attempts": stats.attempts,
                "poll_ticks": stats.poll_ticks,
                "queued": stats.queued,
                "position_at_enqueue": stats.position_at_enqueue,
                "times_skipped": stats.times_skipped,
                "reaped_dead_waiters": stats.reaped_dead_waiters,
            }),
        );
    }
    if !details.is_empty() {
        super::telemetry::set_command_metric_details(serde_json::Value::Object(details));
    }
}

fn render_queue_report(queue: &crate::HostResourceQueueReport) {
    if queue.resources.is_empty() {
        return;
    }
    out!(
        "  queue: position {}{}, waited {}ms, skipped {} time(s)",
        queue.position,
        if queue.queued { "" } else { " (not queued)" },
        queue.waited_ms,
        queue.times_skipped
    );
    for standing in &queue.resources {
        out!(
            "    {} {} — {} waiter(s) ahead ({} unit(s)), {} behind; {} allocated{}; holders: {}",
            standing.kind,
            standing.resource,
            standing.waiters_ahead,
            standing.units_ahead,
            standing.waiters_behind,
            standing.units_allocated,
            standing
                .limit
                .map_or_else(String::new, |limit| format!("/{limit}")),
            if standing.holders.is_empty() {
                "none".to_string()
            } else {
                standing
                    .holders
                    .iter()
                    .map(|holder| holder.lease_id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        );
    }
}

// Keep this off successful acquisition and retry paths. It is observational
// advice after a final refusal, never a reason to alter admission or ownership.
fn contention_advice(
    code: &str,
    capture: impl FnOnce() -> Option<crate::resource_pressure::Report>,
) -> Option<serde_json::Value> {
    if code != "resource_contention" {
        return None;
    }
    let report = capture();
    Some(serde_json::json!({
        "type": "resource_contention_advice",
        "schema": "aethyme.resource-contention-advice/v1",
        "reason": "resource_contention_memory_pressure_unproven",
        "observation": if report.is_some() { "available" } else { "unavailable" },
        "report": report,
        "next_action": "aethyme broker advanced resources pressure --json",
        "cleanup_authorized": false,
    }))
}

fn emit_contention_advice(code: &str) {
    if let Some(advice) = contention_advice(code, || {
        // A global host-resource command can run outside a broker repository.
        // Missing state, capture errors and malformed state are not admission
        // errors; preserve the original refusal and emit unknown diagnostics.
        match open_broker(true) {
            Ok(broker) => broker.resource_pressure_report().ok(),
            Err(_) => None,
        }
    }) {
        eprintln!("{advice}");
    }
}

pub(super) fn render_host_lease(lease: &crate::HostResourceLease) {
    out!(
        "{} generation {} — {} until {}",
        lease.lease_id,
        lease.generation,
        lease.state.as_str(),
        lease.expires_at
    );
    for allocation in &lease.allocations {
        out!(
            "  {:<20} {:<14} {}",
            allocation.key,
            allocation.kind,
            allocation.value
        );
    }
}

pub(super) fn render_host_resource_explanation(explanation: &crate::HostResourceExplanation) {
    out!(
        "Request {} — {}",
        explanation.request_id,
        if explanation.available {
            "available"
        } else {
            "blocked"
        }
    );
    out!(
        "  waitable: {} ({})",
        explanation.wait.waitable,
        explanation.wait.reason
    );
    out!("  action: {}", explanation.wait.action);
    for blocker in &explanation.blockers {
        let conflict = &blocker.conflict;
        out!(
            "  blocker {} [{}] — {}",
            conflict.resource_key,
            conflict.kind,
            conflict.reason
        );
        if let Some(bindable) = blocker.os_bindable {
            out!("    OS port available in requested range: {bindable}");
        }
        if blocker.leases.is_empty() {
            out!("    broker leases: none");
        } else {
            for holder in &blocker.holders {
                out!(
                    "    lease {} generation {} run {} pid {} ({})",
                    holder.lease_id,
                    holder.generation,
                    holder.run_id,
                    holder
                        .holder_pid
                        .map_or_else(|| "-".into(), |pid| pid.to_string()),
                    holder
                        .process_alive
                        .map_or("unknown", |alive| { if alive { "alive" } else { "gone" } })
                );
            }
        }
        out!("    recovery: {}", blocker.recovery);
    }
    if let Some(queue) = &explanation.queue {
        render_queue_report(queue);
    }
}

/// `console` resolves the repository from the current directory rather than
/// from a session id: an operator starting a dev server is not necessarily in
/// a broker session, and requiring one would put coordination behind exactly
/// the step people skip.
pub(super) fn console_context() -> Result<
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

pub(super) fn run_console(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .unwrap_or("status");
    let (config, repository, repo, main_root, worktree_root) = console_context()?;
    let revision = crate::console_revision(&repo)?;
    let identity = crate::console_identity(&config, &repository, &main_root, &worktree_root)
        .with_revision(&revision);
    match action {
        "status" | "list" => {
            let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
            let leases = crate::console_leases(&coordinator.list(false)?, &repository);
            let markers = crate::read_console_markers()?;
            let canonical_fingerprint = crate::worktree_fingerprint(&main_root);
            if parsed.json {
                let running: Vec<_> = leases
                    .iter()
                    .map(|lease| {
                        let marker = crate::console_marker_for_lease(&markers, lease);
                        let health = crate::console_health(lease, marker);
                        let marker_revision = marker.map(|record| {
                            serde_json::json!({
                                "branch": record.marker.branch,
                                "commit": record.marker.commit,
                                "dirty": record.marker.dirty,
                                "integration_branch": record.marker.integration_branch,
                                "integration_head": record.marker.integration_head,
                                "integration_relation": record.marker.integration_relation,
                                "ahead_commits": record.marker.ahead_commits,
                                "behind_commits": record.marker.behind_commits,
                            })
                        });
                        serde_json::json!({
                            "lease_id": lease.lease_id,
                            "port": crate::console_port(lease),
                            "worktree_fingerprint": lease.worktree_fingerprint,
                            "canonical": marker.map_or(
                                lease.worktree_fingerprint == canonical_fingerprint,
                                |record| record.marker.canonical,
                            ),
                            "parallel": marker.is_some_and(|record| record.marker.parallel),
                            "worktree": marker.map(|record| record.marker.worktree.clone()),
                            "branch": marker.map(|record| record.marker.branch.clone()),
                            "commit": marker.map(|record| record.marker.commit.clone()),
                            "dirty": marker.map(|record| record.marker.dirty),
                            "integration_branch": marker.map(|record| record.marker.integration_branch.clone()),
                            "integration_head": marker.and_then(|record| record.marker.integration_head.clone()),
                            "integration_relation": marker.map(|record| record.marker.integration_relation),
                            "ahead_commits": marker.map(|record| record.marker.ahead_commits),
                            "behind_commits": marker.map(|record| record.marker.behind_commits),
                            "revision": marker_revision,
                            "marker": marker.map(|record| serde_json::json!({
                                "path": record.path,
                                "digest": record.marker.marker_digest,
                            })),
                            "state": lease.state.as_str(),
                            "holder_pid": lease.holder_pid,
                            "holder_alive": health.holder_alive,
                            "checkout": health.checkout,
                            "stale": health.is_stale(),
                            "stale_reasons": health.stale_reasons,
                            "stop_command": health
                                .is_stale()
                                .then(|| console_stop_command(&lease.lease_id)),
                            "expires_at": lease.expires_at,
                        })
                    })
                    .collect();
                out!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "identity": identity,
                        "canonical_checkout": main_root,
                        "this_checkout": worktree_root,
                        "stale_count": running
                            .iter()
                            .filter(|row| row["stale"] == serde_json::Value::Bool(true))
                            .count(),
                        "running": running,
                    }))?
                );
            } else {
                out!("Console mode: {}", config.mode.as_str());
                out!("Canonical checkout: {}", main_root.display());
                out!(
                    "This checkout: {} ({})",
                    worktree_root.display(),
                    if identity.canonical {
                        "canonical"
                    } else {
                        "agent worktree — not canonical"
                    }
                );
                out!(
                    "Current revision: {} @ {} ({}, integration: {}{}{})",
                    revision.branch,
                    short_sha(&revision.commit),
                    if revision.dirty { "dirty" } else { "clean" },
                    revision.integration_relation.as_str(),
                    revision
                        .integration_head
                        .as_deref()
                        .map(|head| format!(" @ {}", short_sha(head)))
                        .unwrap_or_default(),
                    if revision.integration_relation
                        == crate::ConsoleIntegrationRelation::Unavailable
                    {
                        " (ref unavailable)"
                    } else {
                        ""
                    }
                );
                if leases.is_empty() {
                    out!("Running consoles: none");
                } else {
                    out!("Running consoles: {}", leases.len());
                    for lease in &leases {
                        let marker = crate::console_marker_for_lease(&markers, lease);
                        let health = crate::console_health(lease, marker);
                        let revision_label = marker.map_or_else(
                            || "marker missing".to_string(),
                            |record| {
                                format!(
                                    "{} @ {}{}",
                                    record.marker.branch,
                                    short_sha(&record.marker.commit),
                                    if record.marker.dirty { " (dirty)" } else { "" }
                                )
                            },
                        );
                        out!(
                            "  {:<10} lease {} port {:<6} pid {:<8} {}{} — {}{} [checkout {}]",
                            lease.state.as_str(),
                            &lease.lease_id[..12.min(lease.lease_id.len())],
                            crate::console_port(lease).unwrap_or("-"),
                            lease
                                .holder_pid
                                .map_or_else(|| "-".into(), |pid| pid.to_string()),
                            &lease.worktree_fingerprint[..12.min(lease.worktree_fingerprint.len())],
                            if lease.worktree_fingerprint == canonical_fingerprint {
                                " (canonical)"
                            } else {
                                " (worktree)"
                            },
                            revision_label,
                            if marker.is_some_and(|record| record.marker.parallel) {
                                " [parallel]"
                            } else {
                                ""
                            },
                            health.checkout.as_str(),
                        );
                        if health.is_stale() {
                            out!(
                                "    stale: {}; stop with: {}",
                                health
                                    .stale_reasons
                                    .iter()
                                    .map(|reason| reason.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", "),
                                console_stop_command(&lease.lease_id),
                            );
                        }
                    }
                }
            }
        }
        "plan" => {
            let Some(request) = crate::console_request_with_options(
                &config,
                &repository,
                &worktree_root,
                "plan",
                None,
                parsed.allow_parallel,
            ) else {
                return unmanaged_notice(parsed.json, "plan");
            };
            let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
            let plan = coordinator.plan(&request)?;
            if parsed.json {
                let mut value = serde_json::to_value(&plan)?;
                value["allow_parallel"] = serde_json::Value::Bool(parsed.allow_parallel);
                out!("{}", serde_json::to_string_pretty(&value)?);
            } else {
                out!(
                    "Console plan ({}) — {} (advisory; run is authoritative)",
                    config.mode.as_str(),
                    if plan.available {
                        "available"
                    } else {
                        "blocked"
                    }
                );
                for allocation in &plan.proposed {
                    out!(
                        "  proposed {:<12} {:<14} {}",
                        allocation.key,
                        allocation.kind,
                        allocation.value
                    );
                }
                for conflict in &plan.conflicts {
                    out!(
                        "  conflict {:<12} {}",
                        conflict.resource_key,
                        conflict.reason
                    );
                }
            }
        }
        "run" => {
            if parsed.exec_command.is_empty() {
                return Err(UsageError::Message(
                    "console run requires -- <command> [args...]".into(),
                ));
            }
            let run_id = format!(
                "pid{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis()
            );
            let Some(request) = crate::console_request_with_options(
                &config,
                &repository,
                &worktree_root,
                &run_id,
                Some(std::process::id()),
                parsed.allow_parallel,
            ) else {
                // Unmanaged reserves nothing, so there is nothing to supervise.
                // Running the command anyway keeps one spelling of "start the
                // console" working in every mode.
                return run_unmanaged_console(&parsed.exec_command, &worktree_root, parsed.json);
            };
            let wait = parsed
                .wait
                .as_deref()
                .map(parse_resource_duration)
                .transpose()?
                .unwrap_or_default();
            let mut coordinator = crate::HostResourceCoordinator::open_default()?;
            let json = parsed.json;
            let mut marker_path = None;
            let marker_repository = repository.clone();
            let marker_worktree = worktree_root.clone();
            let mut phase_timings_ms = std::collections::BTreeMap::new();
            let report = coordinator.run_supervised_with_environment_observed(
                &request,
                wait,
                &parsed.exec_command,
                parsed.cleanup_command.as_deref(),
                &worktree_root,
                |grant| {
                    let marker = crate::ConsoleRuntimeMarker::for_grant(
                        grant,
                        &marker_repository,
                        &marker_worktree,
                        config.mode,
                        identity.canonical,
                        parsed.allow_parallel,
                        &crate::console_revision(&repo).map_err(|error| {
                            std::io::Error::other(format!(
                                "cannot identify console revision: {error}"
                            ))
                        })?,
                    )?;
                    let path = crate::write_console_marker(&marker)?;
                    marker_path = Some(path.clone());
                    if json {
                        eprintln!(
                            "{}",
                            serde_json::json!({
                                "type": "console_marker",
                                "marker": {
                                    "path": path,
                                    "digest": marker.marker_digest,
                                    "repository": marker.repository,
                                    "branch": marker.branch,
                                    "commit": marker.commit,
                                    "dirty": marker.dirty,
                                    "worktree": marker.worktree,
                                    "port": marker.port,
                                    "canonical": marker.canonical,
                                    "parallel": marker.parallel,
                                    "integration_branch": marker.integration_branch,
                                    "integration_head": marker.integration_head,
                                    "integration_relation": marker.integration_relation,
                                    "ahead_commits": marker.ahead_commits,
                                    "behind_commits": marker.behind_commits,
                                },
                            })
                        );
                    } else {
                        eprintln!(
                            "console: source={} branch={} commit={} dirty={} canonical={} integration={} port={} marker={}",
                            marker.worktree,
                            marker.branch,
                            marker.commit,
                            if marker.dirty { "yes" } else { "no" },
                            if marker.canonical { "yes" } else { "no" },
                            marker.integration_relation.as_str(),
                            marker.port,
                            path.display()
                        );
                    }
                    Ok(std::collections::BTreeMap::from([
                        (
                            crate::CONSOLE_MARKER_ENV.to_string(),
                            path.display().to_string(),
                        ),
                        (
                            crate::CONSOLE_MARKER_DIGEST_ENV.to_string(),
                            marker.marker_digest.clone(),
                        ),
                    ]))
                },
                |message| {
                    if json {
                        eprintln!(
                            "{}",
                            serde_json::json!({
                                "type": "console_run_event",
                                "request_id": request.request_id,
                                "message": message,
                            })
                        );
                    } else {
                        eprintln!("console: {message}");
                    }
                },
                |phase, duration_ms| {
                    record_resource_run_phase(&mut phase_timings_ms, phase, duration_ms)
                },
            );
            let report = match report {
                Ok(report) => report,
                // Contention here is the feature, not a fault: in `singular`
                // it means a console is already serving this repository. Say
                // which one instead of reporting a bare resource conflict.
                Err(crate::HostResourceRunError::Resource(
                    crate::HostResourceError::Conflict { conflicts, .. },
                )) => {
                    let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
                    let running = crate::console_leases(&coordinator.list(false)?, &repository);
                    let mut message =
                        String::from("a console is already running for this repository");
                    for lease in &running {
                        message.push_str(&format!(
                            "\n  port {} pid {} (aethyme broker advanced console status)",
                            crate::console_port(lease).unwrap_or("-"),
                            lease
                                .holder_pid
                                .map_or_else(|| "-".into(), |pid| pid.to_string()),
                        ));
                    }
                    if running.is_empty() {
                        for conflict in &conflicts {
                            message.push_str(&format!(
                                "\n  {} {}",
                                conflict.resource_key, conflict.reason
                            ));
                        }
                    }
                    if let Some(path) = marker_path.as_deref() {
                        crate::remove_console_marker(path)?;
                    }
                    return Err(UsageError::Message(message));
                }
                Err(error) => {
                    if let Some(path) = marker_path.as_deref() {
                        crate::remove_console_marker(path)?;
                    }
                    return Err(error.into());
                }
            };
            if let Some(path) = marker_path.as_deref() {
                crate::remove_console_marker(path).map_err(|error| {
                    UsageError::Message(format!(
                        "console stopped but could not remove runtime marker {}: {error}",
                        path.display()
                    ))
                })?;
            }
            if json {
                eprintln!(
                    "{}",
                    serialize_timed_resource_run_report(&report, &phase_timings_ms)?
                );
            } else {
                eprintln!(
                    "console: child={} final={} phases_ms=[{}]",
                    report.child_exit_code,
                    report.final_lease_state.as_str(),
                    format_phase_timings_ms(&phase_timings_ms)
                );
            }
            let exit = if report.child_exit_code != 0 {
                report.child_exit_code
            } else if report.authority_lost
                || report.final_lease_state != crate::HostLeaseState::Released
            {
                70
            } else {
                0
            };
            if exit != 0 {
                note_supervised_failure(&report);
                return Err(UsageError::SilentExit(exit));
            }
        }
        "stop" => stop_console(&parsed, &repository)?,
        other => {
            return Err(UsageError::Message(format!(
                "unknown console action {other:?}; expected status, list, plan, run, or stop"
            )));
        }
    }
    Ok(())
}

fn console_stop_command(lease_id: &str) -> String {
    format!("aethyme broker advanced console stop {lease_id}")
}

/// Why `console stop` declined to signal a console's holder.
fn console_stop_refusal(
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
fn stop_console(parsed: &Parsed, repository: &str) -> Result<(), UsageError> {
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

pub(super) fn unmanaged_notice(json: bool, action: &str) -> Result<(), UsageError> {
    if json {
        out!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "mode": "unmanaged",
                "action": action,
                "reserved": serde_json::Value::Null,
            }))?
        );
    } else {
        out!("Console mode: unmanaged — nothing is reserved and nothing is coordinated.");
    }
    Ok(())
}

/// Unmanaged still runs the command, so a repository can opt out of
/// coordination without every operator learning a second way to start.
pub(super) fn run_unmanaged_console(
    command: &[String],
    cwd: &Path,
    json: bool,
) -> Result<(), UsageError> {
    if !json {
        eprintln!("console: unmanaged mode — no lease, no port reservation");
    }
    let status = std::process::Command::new(&command[0])
        .args(&command[1..])
        .current_dir(cwd)
        .status()
        .map_err(|error| UsageError::Message(error.to_string()))?;
    // A signal-killed child reports no code; 70 keeps it distinguishable from
    // a clean exit rather than collapsing to success.
    let code = status
        .code()
        .and_then(|code| u8::try_from(code).ok())
        .unwrap_or(70);
    if code != 0 {
        return Err(UsageError::SilentExit(code));
    }
    Ok(())
}

pub(super) fn run_resources(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or_else(|| {
            UsageError::Message(
            "resources requires plan, explain, pressure, acquire, run, artifact-run, renew, release, list, or reconcile"
                .into(),
        )
        })?;
    match action {
        "pressure" => {
            if parsed.positional.len() != 1 {
                return Err(UsageError::Message(
                    "resources pressure takes no positional arguments".into(),
                ));
            }
            let reclaim = match (parsed.reclaim_mcp, parsed.idle_hours) {
                (true, Some(idle_hours)) => Some(crate::mcp_processes::ReclaimOptions {
                    idle_hours,
                    apply: parsed.apply,
                }),
                (true, None) => {
                    return Err(UsageError::Message(
                        "resources pressure --reclaim-mcp requires --idle-hours <n>".into(),
                    ));
                }
                (false, idle) if idle.is_some() || parsed.apply => {
                    return Err(UsageError::Message(
                        "--idle-hours and --apply apply only with --reclaim-mcp".into(),
                    ));
                }
                (false, _) => None,
            };
            let report = open_broker(true)?.resource_pressure_report_with(reclaim)?;
            // Both modes retain explicit null/omission semantics and scope.
            out!("{}", serde_json::to_string_pretty(&report)?);
        }
        "plan" | "explain" | "acquire" => {
            let path = parsed.positional.get(1).map(PathBuf::from).ok_or_else(|| {
                UsageError::Message(format!("resources {action} requires <request.json>"))
            })?;
            let request: crate::HostResourceRequest = read_resource_json(&path)?;
            if action == "plan" {
                let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
                let plan = coordinator.plan(&request)?;
                if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&plan)?);
                } else {
                    out!(
                        "Request {} — {} (advisory; acquire is authoritative)",
                        plan.request_id,
                        if plan.available {
                            "available"
                        } else {
                            "blocked"
                        }
                    );
                    for allocation in &plan.proposed {
                        out!(
                            "  proposed {:<20} {:<14} {}",
                            allocation.key,
                            allocation.kind,
                            allocation.value
                        );
                    }
                    for conflict in &plan.conflicts {
                        out!(
                            "  conflict {:<20} {}",
                            conflict.resource_key,
                            conflict.reason
                        );
                    }
                }
            } else if action == "explain" {
                let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
                let explanation = coordinator.explain(&request)?;
                if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&explanation)?);
                } else {
                    render_host_resource_explanation(&explanation);
                }
            } else {
                let mut coordinator = crate::HostResourceCoordinator::open_default()?;
                let wait = parsed
                    .wait
                    .as_deref()
                    .map(parse_resource_duration)
                    .transpose()?
                    .unwrap_or_default();
                let started = std::time::Instant::now();
                // A zero wait makes one non-waiting attempt, which is queued
                // behind every live waiter like any other non-waiting request.
                let acquired = coordinator.acquire_with_wait(&request, wait, |_| {});
                let wait_stats = coordinator.last_wait_stats();
                record_resource_wait_metric(wait_stats, None);
                let grant = match acquired {
                    Ok(grant) => grant,
                    Err(crate::HostResourceError::Conflict {
                        code, conflicts, ..
                    }) if parsed.json => {
                        emit_contention_advice(&code);
                        out!(
                            "{}",
                            serde_json::to_string_pretty(&ResourceAcquireFailure {
                                retryable: code == "resource_contention",
                                code: &code,
                                request_id: &request.request_id,
                                waited_ms: started.elapsed().as_millis(),
                                conflicts: &conflicts,
                                queue: wait_stats.and_then(|stats| stats.final_queue.as_ref()),
                            })?
                        );
                        return Err(UsageError::SilentExit(75));
                    }
                    Err(error) => {
                        if let crate::HostResourceError::Conflict { code, .. } = &error {
                            emit_contention_advice(code);
                        }
                        return Err(error.into());
                    }
                };
                if let Some(path) = parsed.grant_out.as_deref() {
                    write_private_grant(path, &grant)?;
                }
                if parsed.json && parsed.grant_out.is_some() {
                    out!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "lease": grant.lease,
                            "grant_path": parsed.grant_out,
                        }))?
                    );
                } else if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&grant)?);
                } else {
                    render_host_lease(&grant.lease);
                    if let Some(path) = parsed.grant_out {
                        out!("Private grant: {}", path.display());
                    } else {
                        out!("Ownership token: {}", grant.ownership_token);
                        out!("Store the complete JSON grant privately for renew/release.");
                    }
                }
            }
        }
        "renew" | "release" => {
            let mut coordinator = crate::HostResourceCoordinator::open_default()?;
            let argument = parsed.positional.get(1).ok_or_else(|| {
                UsageError::Message(format!("resources {action} requires <grant.json>"))
            })?;
            let path = PathBuf::from(argument);
            // A lease id here is a natural mistake, and reporting it as a missing
            // file sends the operator looking for the wrong thing (issue #139).
            if !path.exists()
                && let Some(lease) = coordinator
                    .list(false)?
                    .into_iter()
                    .find(|lease| &lease.lease_id == argument)
            {
                return Err(UsageError::Message(format!(
                    "resources {action} takes the grant JSON written at acquire, not a lease \
                         id; {argument} is a {} lease. The grant carries the ownership token that \
                         authorizes {action}, and a holder that died leaves none to reuse -- \
                         reclaim that lease instead: aethyme broker advanced resources reconcile \
                         {argument} --confirm {}",
                    lease.state.as_str(),
                    lease.generation,
                )));
            }
            let mut grant: crate::HostResourceGrant = read_resource_json(&path)?;
            if action == "release" {
                refuse_environment_owned(&grant.lease.lease_id, "release")?;
            }
            grant.lease = if action == "renew" {
                let ttl = parsed.ttl_seconds.ok_or_else(|| {
                    UsageError::Message("resources renew requires --ttl <seconds>".into())
                })?;
                let ttl = u64::try_from(ttl)
                    .map_err(|_| UsageError::Message("--ttl must be positive".into()))?;
                coordinator.renew(
                    &grant.lease.lease_id,
                    grant.lease.generation,
                    &grant.ownership_token,
                    ttl,
                )?
            } else {
                coordinator.release(
                    &grant.lease.lease_id,
                    grant.lease.generation,
                    &grant.ownership_token,
                )?
            };
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&grant)?);
            } else {
                render_host_lease(&grant.lease);
            }
        }
        "run" | "artifact-run" => {
            let argument = parsed.positional.get(1).ok_or_else(|| {
                UsageError::Message(if action == "artifact-run" {
                    "resources artifact-run requires <path>".into()
                } else {
                    "resources run requires <request.json>".into()
                })
            })?;
            if parsed.exec_command.is_empty() {
                return Err(UsageError::Message(format!(
                    "resources {action} requires -- <command> [args...]"
                )));
            }
            let request: crate::HostResourceRequest = if action == "artifact-run" {
                if parsed.positional.len() != 2 {
                    return Err(UsageError::Message(
                        "artifact-run requires exactly one repository-relative artifact path"
                            .into(),
                    ));
                }
                let session = parsed.session.ok_or_else(|| {
                    UsageError::Message("artifact-run requires --session <id>".into())
                })?;
                let cwd = std::env::current_dir()
                    .map_err(|error| UsageError::Message(error.to_string()))?;
                crate::artifact_claim::request(&open_broker(true)?, &cwd, session, argument)
                    .map_err(|error| UsageError::Message(error.to_string()))?
            } else {
                read_resource_json(Path::new(argument))?
            };
            let wait = parsed
                .wait
                .as_deref()
                .map(parse_resource_duration)
                .transpose()?
                .unwrap_or_default();
            let cwd =
                std::env::current_dir().map_err(|error| UsageError::Message(error.to_string()))?;
            let mut coordinator = crate::HostResourceCoordinator::open_default()?;
            let json = parsed.json;
            let mut phase_timings_ms = std::collections::BTreeMap::new();
            let report = coordinator.run_supervised_with_environment_observed(
                &request,
                wait,
                &parsed.exec_command,
                parsed.cleanup_command.as_deref(),
                &cwd,
                |_grant| Ok(std::collections::BTreeMap::new()),
                |message| {
                    write_resource_run_event(
                        std::io::stderr().lock(),
                        json,
                        &request.request_id,
                        message,
                    );
                },
                |phase, duration_ms| {
                    record_resource_run_phase(&mut phase_timings_ms, phase, duration_ms)
                },
            );
            let wait_stats = coordinator.last_wait_stats();
            record_resource_wait_metric(wait_stats, Some(&phase_timings_ms));
            let report = match report {
                Ok(report) => report,
                Err(crate::HostResourceRunError::Resource(
                    crate::HostResourceError::Conflict {
                        code, conflicts, ..
                    },
                )) if json => {
                    emit_contention_advice(&code);
                    eprintln!(
                        "{}",
                        serde_json::to_string(&ResourceAcquireFailure {
                            retryable: code == "resource_contention",
                            code: &code,
                            request_id: &request.request_id,
                            waited_ms: wait_stats
                                .map_or(wait.as_millis(), |stats| { u128::from(stats.waited_ms) }),
                            conflicts: &conflicts,
                            queue: wait_stats.and_then(|stats| stats.final_queue.as_ref()),
                        })?
                    );
                    return Err(UsageError::SilentExit(75));
                }
                Err(error) => {
                    if let crate::HostResourceRunError::Resource(
                        crate::HostResourceError::Conflict { code, .. },
                    ) = &error
                    {
                        emit_contention_advice(code);
                    }
                    return Err(error.into());
                }
            };
            if json {
                eprintln!(
                    "{}",
                    serialize_timed_resource_run_report(&report, &phase_timings_ms)?
                );
            } else {
                eprintln!(
                    "resource run: child={} cleanup={} final={} phases_ms=[{}]",
                    report.child_exit_code,
                    report
                        .cleanup_exit_code
                        .map_or_else(|| "not-requested".into(), |code| code.to_string()),
                    report.final_lease_state.as_str(),
                    format_phase_timings_ms(&phase_timings_ms)
                );
            }
            let lifecycle_failed = report.authority_lost
                || report.cleanup_exit_code.is_some_and(|code| code != 0)
                || report.final_lease_state != crate::HostLeaseState::Released;
            let exit = if report.child_exit_code != 0 {
                report.child_exit_code
            } else if lifecycle_failed {
                70
            } else {
                0
            };
            if exit != 0 {
                note_supervised_failure(&report);
                return Err(UsageError::SilentExit(exit));
            }
        }
        "list" => {
            let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
            let leases = coordinator.list(parsed.all)?;
            if parsed.json {
                // The documented JSON shape is a lease array; the queue is
                // reported per request by `explain --json`.
                out!("{}", serde_json::to_string_pretty(&leases)?);
            } else {
                if leases.is_empty() {
                    out!("No active or quarantined host resource leases.");
                } else {
                    for lease in &leases {
                        render_host_lease(lease);
                    }
                }
                let waiting = coordinator.waiting()?;
                if !waiting.is_empty() {
                    out!("Waiting requests (arrival order):");
                    for waiter in &waiting {
                        let demands = waiter
                            .demands
                            .iter()
                            .map(|demand| {
                                let reserved = if demand.reserved { " (reserved)" } else { "" };
                                match demand.units {
                                    Some(units) => format!(
                                        "{} {}:{}/{}{reserved}",
                                        demand.kind,
                                        demand.resource,
                                        units,
                                        demand.limit.unwrap_or(0)
                                    ),
                                    None => {
                                        format!("{} {}{reserved}", demand.kind, demand.resource)
                                    }
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        out!(
                            "  {} position {} — waited {}ms, skipped {} time(s), pid {}: {}",
                            waiter.request_id,
                            waiter.position,
                            waiter.waited_ms,
                            waiter.times_skipped,
                            waiter
                                .waiter_pid
                                .map_or_else(|| "-".into(), |pid| pid.to_string()),
                            demands
                        );
                    }
                }
            }
        }
        "reap" if parsed.dry_run => {
            let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
            let preview = coordinator.preview_dead_holders()?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&preview)?);
            } else {
                out!(
                    "Dry run: {} dead-holder lease(s); {} capacity unit(s) could be reclaimed. No changes made.",
                    preview.candidates.len(),
                    preview.would_reclaim_capacity_units,
                );
                for lease in &preview.candidates {
                    out!(
                        "  lease {} generation {} pid {} — {} capacity unit(s), projected {}",
                        lease.lease_id,
                        lease.generation,
                        lease.holder_pid,
                        lease.capacity_units,
                        lease.state.as_str(),
                    );
                }
                for lease in &preview.not_reaped {
                    out!(
                        "  lease {} retained — {}",
                        lease.lease_id,
                        lease.reason.as_str()
                    );
                }
                out!(
                    "Named resources remain quarantined. This preview stops no processes or containers."
                );
            }
        }
        "reap" => {
            let mut coordinator = crate::HostResourceCoordinator::open_default()?;
            let report = coordinator.reap_dead_holders_with_diagnostics()?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!(
                    "Reaped {} dead holder(s): {} capacity unit(s) reclaimed, {} lease(s) released, {} lease(s) retained for cleanup.",
                    report.report.dead_holders_seen,
                    report.report.reclaimed_capacity_units,
                    report.report.released_leases,
                    report.report.retained_quarantined_leases,
                );
                for lease in &report.report.leases {
                    out!(
                        "  lease {} generation {} pid {} — reclaimed {} capacity unit(s), {}",
                        lease.lease_id,
                        lease.generation,
                        lease.holder_pid,
                        lease.capacity_units,
                        lease.state.as_str(),
                    );
                }
                for lease in &report.not_reaped {
                    out!(
                        "  lease {} not reaped — {}",
                        lease.lease_id,
                        lease.reason.as_str(),
                    );
                }
            }
        }
        "reconcile" => {
            let mut coordinator = crate::HostResourceCoordinator::open_default()?;
            let lease_id = parsed
                .positional
                .get(1)
                .ok_or_else(|| UsageError::Message(RESOURCES_RECONCILE_USAGE.into()))?;
            let generation = parsed
                .confirm
                .as_deref()
                .ok_or_else(|| UsageError::Message(RESOURCES_RECONCILE_USAGE.into()))?
                .parse::<u64>()
                .map_err(|_| {
                    UsageError::Message(format!(
                        "--confirm must be the full numeric generation; {RESOURCES_RECONCILE_USAGE}"
                    ))
                })?;
            refuse_environment_owned(lease_id, "reconcile")?;
            let lease = coordinator.reconcile(lease_id, generation)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&lease)?);
            } else {
                render_host_lease(&lease);
            }
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown resources action {other:?}; expected plan, explain, pressure, acquire, run, artifact-run, renew, release, list, reap, or reconcile"
            )));
        }
    }
    Ok(())
}

/// Leases an environment owns are released only through the environment,
/// after its destroy succeeded (#1211). Releasing or reconciling one here
/// would mark its namespace and ports free while its database or containers
/// may still exist.
fn refuse_environment_owned(lease_id: &str, action: &str) -> Result<(), UsageError> {
    let store = crate::environments::store::default_store_path()
        .map_err(|error| UsageError::Message(error.to_string()))?;
    match crate::environments::lifecycle::environment_owning_lease(&store, lease_id)
        .map_err(|error| UsageError::Message(error.to_string()))?
    {
        Some(env_id) => Err(UsageError::Message(format!(
            "environment_owned: lease {lease_id} belongs to environment {env_id}; resources {action} \
             would free it without destroying what the environment created. Run \
             `aethyme env down {env_id}` (or `aethyme env destroy {env_id} --retry`); if its \
             resources are already gone, `aethyme env destroy {env_id} --abandon --reason \"...\"` \
             records that and releases the leases."
        ))),
        None => Ok(()),
    }
}

/// Record whether the wrapped command failed or the broker's own part of the
/// run did. The broker's part comes first: it needs action even when the
/// command failed too.
fn note_supervised_failure(report: &crate::HostResourceRunReport) {
    if report.authority_lost {
        super::telemetry::set_outcome_reason("resource_authority_lost");
    } else if report.cleanup_exit_code.is_some_and(|code| code != 0) {
        super::telemetry::set_outcome_reason("cleanup_command_failed");
    } else if report.final_lease_state != crate::HostLeaseState::Released {
        super::telemetry::set_outcome_reason("resource_lease_not_released");
    } else {
        super::telemetry::mark_wrapped_command_failure(report.child_signal.is_some());
    }
}

#[cfg(test)]
mod tests {
    use super::console_stop_refusal;
    use crate::console::ConsoleHolderIdentity;
    use crate::{
        ConsoleCheckoutStatus, ConsoleHealth, ConsoleStaleReason, HostLeaseState, HostResourceLease,
    };

    #[test]
    fn resource_json_reads_regular_files_and_rejects_invalid_or_oversize_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("request.json");
        std::fs::write(&path, br#"{"request_id":"owned"}"#).unwrap();
        let value: serde_json::Value = super::read_resource_json(&path).unwrap();
        assert_eq!(value["request_id"], "owned");
        std::fs::write(&path, b"not json").unwrap();
        assert!(super::read_resource_json::<serde_json::Value>(&path).is_err());
        std::fs::File::create(&path)
            .unwrap()
            .set_len(super::HOST_RESOURCE_INPUT_MAX_BYTES + 1)
            .unwrap();
        let error = super::read_resource_json::<serde_json::Value>(&path).unwrap_err();
        assert!(
            matches!(error, super::UsageError::Message(ref message) if message.contains("exceeds")),
            "{error:?}"
        );
        assert!(super::read_resource_json::<serde_json::Value>(dir.path()).is_err());
    }

    #[test]
    fn disconnected_progress_reader_does_not_abort_supervision() {
        struct Disconnected;
        impl std::io::Write for Disconnected {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        super::write_resource_run_event(Disconnected, false, "request", "running");
        super::write_resource_run_event(Disconnected, true, "request", "running");
    }

    #[test]
    fn resource_json_rejects_growth_after_descriptor_verification() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("request.json");
        std::fs::write(&path, b"{}").unwrap();
        let error = super::read_resource_json_with_hook::<serde_json::Value>(&path, || {
            std::fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .unwrap()
                .set_len(super::HOST_RESOURCE_INPUT_MAX_BYTES + 1)
                .unwrap();
        })
        .unwrap_err();
        assert!(
            matches!(error, super::UsageError::Message(ref message) if message.contains("exceeds")),
            "{error:?}"
        );
    }

    #[test]
    fn resource_json_rejects_same_size_mutation_after_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("request.json");
        std::fs::write(&path, b"[1]").unwrap();
        let error = super::read_resource_json_with_hook::<serde_json::Value>(&path, || {
            let mut file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            std::io::Write::write_all(&mut file, b"[2]").unwrap();
            // Set an explicit distinct timestamp; no timing-based filesystem assumption.
            file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(42))
                .unwrap();
        })
        .unwrap_err();
        assert!(
            matches!(error, super::UsageError::Message(ref message) if message.contains("changed while reading")),
            "{error:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn resource_json_rejects_symlinks_and_fifo_without_waiting_for_a_writer() {
        use std::os::unix::ffi::OsStrExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("request.json");
        let target = dir.path().join("target.json");
        std::fs::write(&target, b"{}").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(super::read_resource_json::<serde_json::Value>(&path).is_err());
        std::fs::remove_file(&path).unwrap();
        let fifo = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: the path is a live NUL-terminated buffer in our private directory.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let (send, receive) = std::sync::mpsc::channel();
        let worker_path = path.clone();
        let worker = std::thread::spawn(move || {
            send.send(super::read_resource_json::<serde_json::Value>(&worker_path).is_err())
                .unwrap();
        });
        let result = receive.recv_timeout(std::time::Duration::from_secs(3));
        // An implementation that blocks opening the FIFO must still terminate the test.
        let unblock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        if result.is_err() {
            // Keep the rescue endpoint open until the worker confirms it returned.
            // A second finite wait also avoids joining an unexpectedly stuck worker.
            receive
                .recv_timeout(std::time::Duration::from_secs(3))
                .unwrap();
        }
        drop(unblock);
        worker.join().unwrap();
        assert!(result.unwrap());
    }

    #[test]
    fn pressure_action_resolves_through_the_public_advanced_surface() {
        let args = ["advanced", "resources", "pressure", "--json"].map(str::to_owned);
        let resolution = crate::cli::surface::resolve(&args);
        assert!(resolution.refusal.is_none(), "{:?}", resolution.refusal);
        assert_eq!(resolution.args, ["resources", "pressure", "--json"]);
    }

    #[test]
    fn only_waitable_contention_captures_owner_advice() {
        for code in [
            "capacity_policy_mismatch",
            "orphaned_holder",
            "invalid_request",
        ] {
            assert!(super::contention_advice(code, || panic!("must not sample")).is_none());
        }
        let advice = super::contention_advice("resource_contention", || {
            Some(crate::resource_pressure::Report::over_budget(201))
        })
        .unwrap();
        assert_eq!(advice["schema"], "aethyme.resource-contention-advice/v1");
        assert_eq!(advice["observation"], "available");
        assert_eq!(
            advice["report"]["memory_observation"],
            "session_inventory_over_budget"
        );
        assert_eq!(
            advice["reason"],
            "resource_contention_memory_pressure_unproven"
        );
        assert_eq!(advice["cleanup_authorized"], false);
    }

    #[test]
    fn unavailable_contention_advice_preserves_unknown_memory() {
        let advice = super::contention_advice("resource_contention", || None).unwrap();
        assert_eq!(advice["observation"], "unavailable");
        assert!(advice["report"].is_null());
        assert_eq!(advice["cleanup_authorized"], false);
    }

    const PROVEN: ConsoleHolderIdentity = ConsoleHolderIdentity::Proven;

    fn lease(state: HostLeaseState, holder_pid: Option<u32>) -> HostResourceLease {
        HostResourceLease {
            lease_id: "0123456789abcdef0123456789abcdef".into(),
            request_id: "r".into(),
            repository: "repo".into(),
            worktree_fingerprint: "fp".into(),
            run_id: "run".into(),
            generation: 1,
            state,
            holder_pid,
            created_at: 0,
            expires_at: 0,
            released_at: None,
            allocations: Vec::new(),
        }
    }

    fn health(checkout: ConsoleCheckoutStatus, holder_alive: Option<bool>) -> ConsoleHealth {
        ConsoleHealth {
            checkout,
            holder_alive,
            stale_reasons: if checkout == ConsoleCheckoutStatus::Missing {
                vec![ConsoleStaleReason::WorktreeMissing]
            } else {
                Vec::new()
            },
        }
    }

    #[test]
    fn a_stale_console_with_a_live_active_holder_may_be_stopped() {
        let lease = lease(HostLeaseState::Active, Some(42));
        let health = health(ConsoleCheckoutStatus::Missing, Some(true));
        assert_eq!(console_stop_refusal(&lease, &health, false, PROVEN), None);
    }

    #[test]
    fn a_live_console_needs_force() {
        let lease = lease(HostLeaseState::Active, Some(42));
        let health = health(ConsoleCheckoutStatus::Present, Some(true));
        let refusal = console_stop_refusal(&lease, &health, false, PROVEN).unwrap();
        assert!(refusal.contains("--force"), "{refusal}");
        assert_eq!(console_stop_refusal(&lease, &health, true, PROVEN), None);
    }

    /// `--force` overrides only the live-console guard, never the identity
    /// guards: a wrong pid is not made right by insisting.
    #[test]
    fn force_never_signals_an_unproven_holder() {
        let missing = health(ConsoleCheckoutStatus::Missing, Some(true));
        let expired = lease(HostLeaseState::Quarantined, Some(42));
        assert!(console_stop_refusal(&expired, &missing, true, PROVEN).is_some());
        let active = lease(HostLeaseState::Active, Some(42));
        let replaced = ConsoleHolderIdentity::Replaced;
        assert!(console_stop_refusal(&active, &missing, true, replaced).is_some());
        let unheld = lease(HostLeaseState::Active, None);
        assert!(console_stop_refusal(&unheld, &missing, true, PROVEN).is_some());
    }

    /// A pid whose start time this host cannot report may have been reused;
    /// unknown is refused like reused, even for a stale console under --force.
    #[test]
    fn an_unproven_holder_is_refused_even_with_force() {
        let lease = lease(HostLeaseState::Active, Some(42));
        let missing = health(ConsoleCheckoutStatus::Missing, Some(true));
        let unproven = ConsoleHolderIdentity::Unproven;
        let refusal = console_stop_refusal(&lease, &missing, true, unproven).unwrap();
        assert!(refusal.contains("cannot prove pid 42"), "{refusal}");
    }

    /// Without a verified marker the lease is tied to no checkout, so a
    /// live console of uncertain ownership is never signalled.
    #[test]
    fn a_console_of_unknown_ownership_is_refused_even_with_force() {
        let lease = lease(HostLeaseState::Active, Some(42));
        let unknown = health(ConsoleCheckoutStatus::Unknown, Some(true));
        let refusal = console_stop_refusal(&lease, &unknown, true, PROVEN).unwrap();
        assert!(refusal.contains("ownership is unproven"), "{refusal}");
    }

    #[test]
    fn a_gone_holder_points_at_resource_reap() {
        let lease = lease(HostLeaseState::Active, Some(42));
        let health = health(ConsoleCheckoutStatus::Missing, Some(false));
        let refusal = console_stop_refusal(&lease, &health, true, PROVEN).unwrap();
        let command = refusal.split('`').nth(1).expect("recovery command");
        assert_eq!(command, "aethyme broker gc reap");
        let args = command
            .strip_prefix("aethyme broker ")
            .unwrap()
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let resolved = crate::cli::surface::resolve(&args);
        assert_eq!(resolved.refusal, None);
        assert_eq!(resolved.args, ["resources", "reap"]);
    }
}
