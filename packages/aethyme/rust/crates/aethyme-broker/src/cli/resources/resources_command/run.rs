//! Running a command under a resource lease.

use super::*;

pub(super) fn resources_run(parsed: &Parsed, action: &str) -> Result<(), UsageError> {
    let direct = action == "run" && parsed.units.is_some();
    if direct && parsed.positional.len() > 1 {
        return Err(UsageError::Message(
            "resources run takes a request file or --units, not both".into(),
        ));
    }
    let argument = parsed.positional.get(1).map(String::as_str);
    let argument = argument.or(direct.then_some("")).ok_or_else(|| {
        UsageError::Message(if action == "artifact-run" {
            "resources artifact-run requires <path>".into()
        } else {
            "resources run requires <request.json> or --units <1-6>".into()
        })
    })?;
    if parsed.exec_command.is_empty() {
        return Err(UsageError::Message(format!(
            "resources {action} requires -- <command> [args...]"
        )));
    }
    let request = run_request(parsed, action, argument)?;
    let wait = parsed
        .wait
        .as_deref()
        .map(parse_resource_duration)
        .transpose()?
        .unwrap_or_default();
    let cwd = std::env::current_dir().map_err(|error| UsageError::Message(error.to_string()))?;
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
            write_resource_run_event(std::io::stderr().lock(), json, &request.request_id, message);
        },
        |phase, duration_ms| record_resource_run_phase(&mut phase_timings_ms, phase, duration_ms),
    );
    let wait_stats = coordinator.last_wait_stats();
    record_resource_wait_metric(wait_stats, Some(&phase_timings_ms));
    let report = match report {
        Ok(report) => report,
        Err(error) => {
            return Err(run_failure(
                error,
                json,
                &request.request_id,
                wait,
                wait_stats,
            )?);
        }
    };
    finish_run(&report, json, &phase_timings_ms)?;
    Ok(())
}

fn run_request(
    parsed: &Parsed,
    action: &str,
    argument: &str,
) -> Result<crate::HostResourceRequest, UsageError> {
    let request: crate::HostResourceRequest = if action == "artifact-run" {
        if parsed.positional.len() != 2 {
            return Err(UsageError::Message(
                "artifact-run requires exactly one repository-relative artifact path".into(),
            ));
        }
        let session = parsed
            .session
            .ok_or_else(|| UsageError::Message("artifact-run requires --session <id>".into()))?;
        let cwd =
            std::env::current_dir().map_err(|error| UsageError::Message(error.to_string()))?;
        crate::artifact_claim::request(&open_broker(true)?, &cwd, session, argument)
            .map_err(|error| UsageError::Message(error.to_string()))?
    } else if let Some(units) = parsed.units {
        slot_request(units, parsed.labels.first().map(String::as_str))?
    } else {
        read_resource_json(Path::new(argument))?
    };
    Ok(request)
}

/// The request `--units` stands for: a share of the pool every heavy command
/// on this host uses, following memory pressure.
fn slot_request(units: u32, label: Option<&str>) -> Result<crate::HostResourceRequest, UsageError> {
    const LIMIT: u32 = 6;
    if units > LIMIT {
        return Err(UsageError::Message(format!(
            "--units must be between 1 and {LIMIT}"
        )));
    }
    let label: String = label
        .unwrap_or("command")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(32)
        .collect();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let id = format!("aethyme-slot-{label}-{}-{nanos}", std::process::id());
    let cwd = std::env::current_dir().map_err(|error| UsageError::Message(error.to_string()))?;
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(cwd.as_os_str().as_encoded_bytes());
    Ok(crate::HostResourceRequest {
        schema_version: 1,
        request_id: id.clone(),
        repository: "host-slot".into(),
        worktree_fingerprint: digest.iter().map(|byte| format!("{byte:02x}")).collect(),
        run_id: id,
        ttl_seconds: 300,
        holder_pid: Some(std::process::id()),
        resources: vec![crate::HostResourceRequirement {
            key: "host_build".into(),
            resource: crate::HostResourceKind::Capacity {
                pool: crate::resources::HOST_BUILD_POOL.into(),
                units,
                limit: LIMIT,
                pressure: Some(crate::resources::CapacityPressure::Memory),
            },
        }],
    })
}
