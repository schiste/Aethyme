//! Preparing and configuring a verifier.

use super::*;

/// Compute an acceptance-policy ID before writing it into an immutable target
/// proposal. This is pure validation and does not appoint a producer.
pub(in super::super) fn verifier_policy_id(_root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(rest, &["--file"], &[])?;
    let policy: verifier::VerifierPolicy = read_operator(flags.one("--file")?)?;
    let record = policy
        .record()
        .map_err(|e| Failure::domain("verifier_policy", e.to_string()))?;
    Ok((
        json!({"schema":"aethyme.collab-verifier-policy-id/experimental-v0","policy":record.id().as_str(),"profile":policy.profile,"runtime":policy.runtime,"image":policy.image,"harness":policy.harness,"inventory":policy.inventory,"appoints_producer":false}),
        format!(
            "verifier policy {} validated; no producer appointed\n",
            record.id().as_str()
        ),
    ))
}

/// Retain an exact harness commit and its canonical literal inventory, then
/// derive the runtime and policy identities from the explicit Docker endpoint.
/// This produces no verifier authority or workload dispatch.
pub(in super::super) fn verifier_prepare(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(
        rest,
        &[
            "--harness-repo",
            "--commit",
            "--inventory",
            "--operation",
            "--docker",
            "--endpoint",
            "--file",
        ],
        &[],
    )?;
    let plan: verifier::VerifierPlan = read_operator(flags.one("--file")?)?;
    let inventory = read_operator_bytes(flags.one("--inventory")?, 4 * 1024 * 1024)?;
    let repository = std::path::PathBuf::from(flags.one("--harness-repo")?);
    let docker = std::path::PathBuf::from(flags.one("--docker")?);
    if !repository.is_absolute() || !docker.is_absolute() {
        return Err(Failure::usage(
            "absolute harness repository and Docker CLI paths are required",
        ));
    }
    let operation = OperationId::parse(flags.one("--operation")?)
        .map_err(|error| Failure::usage(error.to_string()))?;
    let mut store = open(root)?;
    let prepared = verifier::prepare(
        &mut store,
        verifier::VerifierPreparationRequest {
            operation_id: operation,
            harness_repository: &repository,
            harness_commit: flags.one("--commit")?,
            inventory_bytes: &inventory,
            plan,
            docker_cli: docker,
            endpoint: flags.one("--endpoint")?,
        },
    )
    .map_err(|error| Failure::domain("verifier_preparation", error.to_string()))?;
    let capture = &prepared.capture;
    let policy = serde_json::to_value(&prepared.policy)
        .map_err(|error| Failure::domain("verifier_preparation", error.to_string()))?;
    let runtime = serde_json::to_value(&prepared.runtime)
        .map_err(|error| Failure::domain("verifier_preparation", error.to_string()))?;
    Ok((
        json!({
            "schema":"aethyme.collab-verifier-prepare/experimental-v0",
            "policy":policy,
            "policy_id":prepared.policy_id.as_str(),
            "runtime":runtime,
            "runtime_id":prepared.policy.runtime,
            "harness_snapshot":prepared.policy.harness,
            "inventory_id":prepared.policy.inventory,
            "inventory_sha256":prepared.inventory_sha256,
            "inventory_cases":prepared.inventory_cases,
            "capture":{
                "operation":capture.operation_id.as_str(),
                "status":capture.status,
                "durability":capture.durability,
                "contribution":capture.contribution.as_str(),
                "base":capture.base.as_str(),
                "result":capture.result.as_str(),
                "retention":"until_released"
            },
            "producer_configured":false,
            "dispatch_started":false
        }),
        format!(
            "verifier policy {} prepared from retained harness {}; no producer appointed and no work dispatched\n",
            prepared.policy_id.as_str(),
            prepared.policy.harness
        ),
    ))
}

/// Appoint or rotate a producer with an explicit compare-and-swap generation.
pub(in super::super) fn verifier_configure(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(
        rest,
        &[
            "--target",
            "--issuer",
            "--producer",
            "--expected-generation",
            "--file",
        ],
        &[],
    )?;
    let policy: verifier::VerifierPolicy = read_operator(flags.one("--file")?)?;
    let expected = match flags.one("--expected-generation")? {
        "none" => None,
        value => {
            let generation = value
                .parse::<i64>()
                .map_err(|_| Failure::usage("--expected-generation must be `none` or positive"))?;
            if generation < 1 {
                return Err(Failure::usage(
                    "--expected-generation must be `none` or positive",
                ));
            }
            Some(generation)
        }
    };
    let mut store = open(root)?;
    let owner = existing_owner(&mut store, flags.one("--target")?, flags.one("--issuer")?)?;
    let permit = verifier::configure(
        &mut store,
        &owner,
        flags.one("--producer")?,
        expected,
        policy,
    )
    .map_err(|e| Failure::domain("verifier_configuration", e.to_string()))?;
    let policy_id = permit
        .policy()
        .record()
        .map_err(|e| Failure::domain("verifier_policy", e.to_string()))?
        .id();
    Ok((
        json!({"schema":"aethyme.collab-verifier-configure/experimental-v0","target":owner.target(),"producer":permit.producer(),"generation":permit.generation(),"policy":policy_id.as_str(),"dispatch_started":false}),
        format!(
            "producer {} appointed at generation {}; no dispatch started\n",
            permit.producer(),
            permit.generation()
        ),
    ))
}
