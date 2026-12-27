//! The budget commands.

use super::*;

/// Configure the immutable project-wide budget before any objective is
/// admitted. The policy is a bounded operator file and the stored ID is the
/// canonical policy identity, so a lost response can be checked by retrying
/// the same file without replenishing the cap.
pub(in super::super) fn budget_project_configure(
    root: &Path,
    rest: &[&str],
) -> Result<Output, Failure> {
    let flags = Flags::parse(rest, &["--target", "--issuer", "--file"], &[])?;
    let policy: budget::ProjectPolicy = read_operator(flags.one("--file")?)?;
    let mut store = open(root)?;
    let owner = existing_owner(&mut store, flags.one("--target")?, flags.one("--issuer")?)?;
    let id = budget::configure_project(&mut store, &owner, policy)
        .map_err(|e| Failure::domain("budget_configuration", e.to_string()))?;
    Ok((
        json!({"schema":"aethyme.collab-budget-project-configure/experimental-v0","target":owner.target(),"policy":id.as_str(),"immutable":true,"grants_model_dispatch":false}),
        format!(
            "project budget policy {} recorded; no work dispatched\n",
            id.as_str()
        ),
    ))
}

/// Authorize one immutable objective cap for the selected target revision.
pub(in super::super) fn budget_objective_authorize(
    root: &Path,
    rest: &[&str],
) -> Result<Output, Failure> {
    let flags = Flags::parse(rest, &["--target", "--issuer", "--file"], &[])?;
    let cap: budget::Units = read_operator(flags.one("--file")?)?;
    let mut store = open(root)?;
    let owner = existing_owner(&mut store, flags.one("--target")?, flags.one("--issuer")?)?;
    let id = budget::authorize_objective(&mut store, &owner, cap)
        .map_err(|e| Failure::domain("budget_configuration", e.to_string()))?;
    Ok((
        json!({"schema":"aethyme.collab-budget-objective-authorize/experimental-v0","target":owner.target(),"authorization":id.as_str(),"immutable":true,"grants_model_dispatch":false}),
        format!(
            "objective cap {} recorded; no work dispatched\n",
            id.as_str()
        ),
    ))
}

/// Read immutable budget appointments and ledger status after a lost response.
pub(in super::super) fn budget_status(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(
        rest,
        &["--target", "--issuer", "--reservation", "--nonce"],
        &[],
    )?;
    if flags.0.contains_key("--reservation") && flags.0.contains_key("--nonce") {
        return Err(Failure::usage(
            "--reservation and --nonce are mutually exclusive",
        ));
    }
    let reservation = flags
        .0
        .get("--reservation")
        .and_then(|values| values.first())
        .map(|value| parse_record(value))
        .transpose()?;
    let nonce = flags
        .0
        .get("--nonce")
        .and_then(|values| values.first())
        .copied();
    let store = open(root)?;
    let status = budget::status(
        &store,
        flags.one("--target")?,
        flags.one("--issuer")?,
        reservation.as_ref(),
        nonce,
    )
    .map_err(|error| Failure::domain("budget_status", error.to_string()))?;
    let reservations_shown = status.reservations.len();
    let omitted = status
        .reservation_count
        .saturating_sub(reservations_shown as u64);
    let target_name = status.target.clone();
    let nonce_summary = status.nonce_lookup.as_ref().map(|lookup| {
        match lookup.outcome {
            budget::NonceLookupOutcome::NotFound => "no reservation matches this target and nonce",
            budget::NonceLookupOutcome::Found => {
                "one matching reservation found; no work was retried"
            }
            budget::NonceLookupOutcome::Ambiguous => {
                "multiple matching reservations; inspect ledger before acting"
            }
        }
        .to_owned()
    });
    Ok((
        json!({
            "schema":"aethyme.collab-budget-status/experimental-v0",
            "status":status,
            "reservation_page_limit":budget::STATUS_RESERVATION_LIMIT,
            "reservation_rows_omitted":omitted,
            "charged_is_root_ledger_amount_not_measured_usage":true,
            "grants_dispatch":false
        }),
        format!(
            "budget status for {target_name}: {} of {} reservation rows shown{}{}; no dispatch authority granted\n",
            reservations_shown,
            status.reservation_count,
            if omitted > 0 {
                format!("; {omitted} older rows omitted")
            } else {
                String::new()
            },
            nonce_summary
                .map(|summary| format!("; {summary}"))
                .unwrap_or_default()
        ),
    ))
}
