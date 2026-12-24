//! Running a target.

use super::*;

pub(in super::super) fn target_run(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    use crate::execution_supervisor::DockerExecutor;
    use crate::execution_verifier;
    use crate::local_controller::{self as controller, ServicePolicy};
    let flags = Flags::parse(
        rest,
        &[
            "--target",
            "--issuer",
            "--appointment",
            "--resources",
            "--producer",
            "--generation",
            "--session",
            "--remote",
            "--destination",
            "--docker",
            "--endpoint",
            "--timeout",
            "--authorization",
            "--allow-replacement",
        ],
        &[],
    )?;
    let policy: ServicePolicy = read_operator(flags.one("--appointment")?)?;
    let resources: ResourceAppointment = read_operator(flags.one("--resources")?)?;
    let generation = flags
        .one("--generation")?
        .parse::<i64>()
        .map_err(|_| Failure::usage("positive producer generation required"))?;
    let session = flags
        .one("--session")?
        .parse::<i64>()
        .map_err(|_| Failure::usage("positive broker session required"))?;
    let timeout = flags
        .one("--timeout")?
        .parse::<u64>()
        .map_err(|_| Failure::usage("finite transport timeout required"))?;
    let replacement = match flags.one("--allow-replacement")? {
        "yes" => true,
        "no" => false,
        _ => return Err(Failure::usage("--allow-replacement requires yes or no")),
    };
    if generation < 1 || session < 1 || !(1..=60).contains(&timeout) {
        return Err(Failure::usage(
            "positive identities and timeout at most60 seconds required",
        ));
    }
    let cli = std::path::PathBuf::from(flags.one("--docker")?);
    let endpoint = flags.one("--endpoint")?;
    if !cli.is_absolute()
        || !resources.host_state.is_absolute()
        || !resources.temporary_root.is_absolute()
    {
        return Err(Failure::usage(
            "absolute native client and resource paths required",
        ));
    }
    let mut store = open(root)?;
    let owner = existing_owner(&mut store, flags.one("--target")?, flags.one("--issuer")?)?;
    let mut broker =
        crate::Broker::open(root).map_err(|e| Failure::domain("broker", e.to_string()))?;
    let carrier = crate::local_source_transport::GitCarrier::new(
        &mut broker,
        session,
        flags.one("--remote")?,
        flags.one("--destination")?,
        timeout,
        flags.one("--authorization")?,
        replacement,
    )
    .map_err(|e| Failure::domain("transport", e.to_string()))?;
    crate::local_controller::bare_destination::validate_endpoint(&carrier.identity.push_url)
        .map_err(|e| {
            Failure::refused(
                "unsupported_profile",
                e.to_string(),
                "appoint an exact local bare Git destination without linked worktrees",
            )
        })?;
    let permit =
        execution_verifier::existing_permit(&store, &owner, flags.one("--producer")?, generation)
            .map_err(|e| Failure::domain("verifier_authority", e.to_string()))?;
    let native = DockerExecutor::probe_at(cli, endpoint)
        .map_err(|e| Failure::domain("native_runtime", e.to_string()))?;
    let resource_policy = crate::execution_resources::ResourcePolicy {
        host_state: resources.host_state,
        temporary_root: resources.temporary_root,
        runtime: native.runtime().id(),
        daemon: native.runtime().daemon_id.clone(),
        meter_image: resources.meter_image,
        memory_mib: resources.memory_mib,
        disk_mib: resources.disk_mib,
        process_slots: resources.process_slots,
        job_slots: resources.job_slots,
        host_floor_bytes: resources.host_floor_bytes,
        daemon_floor_bytes: resources.daemon_floor_bytes,
    };
    let executor = native
        .with_resources(resource_policy)
        .map_err(|e| Failure::domain("host_resources", e.to_string()))?;
    let report = controller::serve(
        &mut store,
        &owner,
        &mut broker,
        &carrier,
        &executor,
        &permit,
        &policy,
        &std::sync::atomic::AtomicBool::new(false),
    )
    .map_err(|e| Failure::domain("controller", e.to_string()))?;
    let text = format!(
        "Local appointment {}: {:?}; {} accepted wave(s) in {} tick(s)\n",
        report.appointment,
        report.outcome,
        report.completions.len(),
        report.ticks
    );
    Ok((
        serde_json::to_value(report)
            .map_err(|e| Failure::domain("controller_report", e.to_string()))?,
        text,
    ))
}

pub(in super::super) fn unsupported() -> Failure {
    Failure::refused(
        "unsupported_profile",
        "no qualified appointed adapter is installed for this lifecycle command",
        "use the reviewed Local package APIs with an explicitly qualified native adapter; gate integration and composition qualification remain pending",
    )
}
