//! Preparing and tracking a dispatched resolution.

use super::*;

pub(in super::super) fn prepare(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(
        rest,
        &[
            "--request",
            "--object",
            "--session-label",
            "--client-key",
            "--limits",
            "--target",
            "--issuer",
            "--wave",
            "--version",
        ],
        &[],
    )?;
    let current = CurrentWave::parse(&flags)?;
    let record = request(&flags)?;
    let label = flags.one("--session-label")?;
    let key = flags.one("--client-key")?;
    let bytes = read_operator_bytes(flags.one("--limits")?, MAX_LIMITS_DOCUMENT)?;
    let limits: DispatchLimits = serde_json::from_slice(&bytes)
        .map_err(|error| Failure::usage(format!("invalid resolution limits: {error}")))?;
    limits.validate().map_err(error)?;
    let mut store = open(root)?;
    let (_owner, _authority) = current.acquire(&mut store, root, &record)?;
    match resolution_api::begin_attempt(&mut store, root, &record, label, key, limits)
        .map_err(error)?
    {
        BeginResolutionAttempt::Started {
            status,
            request,
            input_manifest,
        } => output(
            "aethyme.collab-resolution-prepare/experimental-v0",
            json!({"started":true,"status":status.to_json(),"packet":request.export_json(&status,&input_manifest).map_err(error)?}),
        ),
        BeginResolutionAttempt::Existing(status) => output(
            "aethyme.collab-resolution-prepare/experimental-v0",
            json!({"started":false,"status":status.to_json(),"packet":null}),
        ),
        BeginResolutionAttempt::BudgetExhausted(allowance) => Err(Failure::refused(
            "budget_exhausted",
            format!(
                "resolution decision used {} of {} attempts",
                allowance.used, allowance.limit
            ),
            "inspect the existing attempts; preparing another packet cannot replenish this allowance",
        )),
    }
}

pub(in super::super) fn status(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(rest, &["--attempt", "--session-label"], &[])?;
    let token = flags.one("--attempt")?;
    let label = flags.one("--session-label")?;
    let snapshot = observe(root)?;
    let status =
        resolution_api::attempt_status_from_connection(snapshot.connection(), token, label)
            .map_err(error)?;
    output(
        "aethyme.collab-resolution-status/experimental-v0",
        json!({"status":status.to_json()}),
    )
}

/// Record the intent before an operator hands the packet to a local agent.
/// This is ledger bookkeeping; it never starts or authorizes a process.
pub(in super::super) fn mark_dispatching(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(
        rest,
        &[
            "--attempt",
            "--session-label",
            "--target",
            "--issuer",
            "--wave",
            "--version",
        ],
        &[],
    )?;
    let current = CurrentWave::parse(&flags)?;
    let token = flags.one("--attempt")?;
    let label = flags.one("--session-label")?;
    let mut store = open(root)?;
    let prior = resolution_api::attempt_status(&store, token, label).map_err(error)?;
    let (_owner, _authority) = current.acquire(&mut store, root, &prior.request)?;
    let status =
        resolution_api::mark_attempt_dispatching(&mut store, token, label).map_err(error)?;
    output(
        "aethyme.collab-resolution-mark-dispatching/experimental-v0",
        json!({"status":status.to_json()}),
    )
}

pub(in super::super) fn mark_unknown(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(rest, &["--attempt", "--session-label", "--detail"], &[])?;
    let token = flags.one("--attempt")?;
    let label = flags.one("--session-label")?;
    let detail = read_operator_bytes(flags.one("--detail")?, 4096)?;
    let detail = std::str::from_utf8(&detail)
        .map_err(|_| Failure::usage("unknown-attempt detail must be UTF-8"))?;
    if detail.trim().is_empty() {
        return Err(Failure::usage("unknown-attempt detail must not be empty"));
    }
    let mut store = open(root)?;
    let status =
        resolution_api::mark_attempt_unknown(&mut store, token, label, detail).map_err(error)?;
    output(
        "aethyme.collab-resolution-mark-unknown/experimental-v0",
        json!({"status":status.to_json(),"automatic_replay":false}),
    )
}
