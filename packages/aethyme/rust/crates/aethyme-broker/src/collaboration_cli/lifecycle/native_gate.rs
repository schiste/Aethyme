//! Retention of native gate results, and target changes.

use super::*;

pub(in super::super) fn native_gate_retention(
    root: &Path,
    rest: &[&str],
) -> Result<Output, Failure> {
    use crate::native_gates as native;
    let Some(verb @ ("list" | "status" | "release")) = rest.first().copied() else {
        return Err(Failure::usage(
            "native-gates requires list, status, or release",
        ));
    };
    let flags = Flags::parse(&rest[1..], &["--target", "--issuer", "--job"], &[])?;
    let name = flags.one("--target")?;
    let issuer = flags.one("--issuer")?;
    if verb == "list" && flags.0.contains_key("--job") {
        return Err(Failure::usage("native-gates list does not take --job"));
    }
    if verb != "list" && !flags.0.contains_key("--job") {
        return Err(Failure::usage(
            "native-gates status and release require --job",
        ));
    }
    let key = if verb == "list" {
        None
    } else {
        Some(parse_record(flags.one("--job")?)?)
    };
    let mut store = open(root)?;
    let owner = existing_owner(&mut store, name, issuer)?;
    match verb {
        "list" => {
            let listing = native::list_retention(&store, &owner).map_err(native_gate_error)?;
            let jobs: Vec<Value> = listing
                .jobs
                .iter()
                .map(|job| {
                    json!({
                        "id":job.id,
                        "target":job.target,
                        "state":job.state,
                        "roots_retained":job.roots_released_ms.is_none(),
                        "roots_released_ms":job.roots_released_ms,
                    })
                })
                .collect();
            let job_count = jobs.len();
            Ok((
                json!({"schema":"aethyme.native-gate-retention/experimental-v1","action":"list","jobs":jobs,"truncated":listing.truncated}),
                format!(
                    "{} native gate job(s) listed{}\n",
                    job_count,
                    if listing.truncated {
                        "; list truncated at 500"
                    } else {
                        ""
                    }
                ),
            ))
        }
        "status" => {
            let job = native::retention_status_for(&store, &owner, key.as_ref().unwrap())
                .map_err(native_gate_error)?;
            let roots_retained = job.roots_released_ms.is_none();
            let job_id = job.id.clone();
            let state = job.state.clone();
            Ok((
                json!({"schema":"aethyme.native-gate-retention/experimental-v1","action":"status","job":job,"roots_retained":roots_retained}),
                format!(
                    "native gate job {job_id}: {state}, roots {}\n",
                    if roots_retained {
                        "retained"
                    } else {
                        "released"
                    }
                ),
            ))
        }
        "release" => {
            let release = native::release_roots(&mut store, &owner, key.as_ref().unwrap())
                .map_err(native_gate_error)?;
            let roots_retained = release.job.roots_released_ms.is_none();
            let job_id = release.job.id.clone();
            let status = release.status;
            Ok((
                json!({"schema":"aethyme.native-gate-retention/experimental-v1","action":"release","result":release,"roots_retained":roots_retained,"dispatch_authority_granted":false}),
                format!(
                    "native gate job {job_id}: {status:?}; roots {}\n",
                    if roots_retained {
                        "retained"
                    } else {
                        "released"
                    }
                ),
            ))
        }
        _ => unreachable!(),
    }
}

pub(in super::super) fn target_change(
    root: &Path,
    verb: &str,
    rest: &[&str],
) -> Result<Output, Failure> {
    let extra = match verb {
        "propose" => "--file",
        "select" => "--revision",
        _ => "--version",
    };
    let flags = Flags::parse(rest, &["--target", "--issuer", extra], &[])?;
    let name = flags.one("--target")?;
    let issuer = flags.one("--issuer")?;
    // Parse all command input before writable state or appointment.
    let spec = if verb == "propose" {
        Some(read_spec(flags.one("--file")?)?)
    } else {
        None
    };
    let revision = if verb == "select" {
        Some(parse_record(flags.one("--revision")?)?)
    } else {
        None
    };
    let expected = if matches!(verb, "hold" | "resume") {
        Some(version(&flags)?)
    } else {
        None
    };
    let mut store = open(root)?;
    let owner = if let Some(spec) = &spec {
        target::validate_proposal(&store, spec.clone()).map_err(target_error)?;
        target::acquire_controller(&mut store, name, issuer).map_err(target_error)?
    } else {
        existing_owner(&mut store, name, issuer)?
    };
    let proposal = if let Some(spec) = spec {
        Some(target::propose_revision(&mut store, &owner, spec).map_err(target_error)?)
    } else {
        None
    };
    if let Some(revision) = revision {
        target::select_revision(&mut store, &owner, &revision).map_err(target_error)?;
    }
    if verb == "hold" {
        target::transition(
            &mut store,
            &owner,
            expected.unwrap(),
            target::Phase::WaitingForInput,
        )
        .map_err(target_error)?;
    }
    if verb == "resume" {
        target::resume(&mut store, &owner, expected.unwrap()).map_err(target_error)?;
    }
    let status = target::status(&store, name).map_err(target_error)?;
    Ok((
        json!({"schema":"aethyme.collab-target-change/experimental-v0","operation":verb,"target":name,"proposal":proposal.map(|r|r.id.to_string()),"status":{"revision":status.revision.map(|r|r.to_string()),"phase":status.phase,"resume_phase":status.resume_phase,"version":status.version},"dispatch_started":false}),
        format!("target {name}: {verb}; no work dispatched\n"),
    ))
}
