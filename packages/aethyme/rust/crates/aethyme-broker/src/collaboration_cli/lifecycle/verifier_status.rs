//! Verifier status and revocation.

use super::*;

/// Read producer generation without changing authority.
pub(in super::super) fn verifier_status(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(rest, &["--target", "--issuer", "--producer"], &[])?;
    let target_name = flags.one("--target")?;
    let issuer = flags.one("--issuer")?;
    let producer = flags.one("--producer")?;
    let snapshot = observe(root)?;
    require_table(&snapshot, "local_verifier_producers")?;
    let _response = response::response_use_for_project_dir(&snapshot.project_dir)
        .map_err(|error| Failure::domain("sensitive_response", error.to_string()))?;
    let target_issuer: Option<String> = snapshot
        .connection()
        .query_row(
            "SELECT issuer FROM local_targets WHERE target=?1",
            [target_name],
            |row| row.get(0),
        )
        .optional()
        .map_err(sqlite)?;
    if target_issuer.as_deref() != Some(issuer) {
        return Err(Failure::refused(
            if target_issuer.is_none() {
                "target_missing"
            } else {
                "issuer_mismatch"
            },
            "target and issuer must match before producer status is read",
            "inspect the appointed target and use its issuer label",
        ));
    }
    let row: Option<(i64, String, String, bool)> = snapshot
        .connection()
        .query_row(
            "SELECT generation,policy,epoch,revoked FROM local_verifier_producers WHERE target=?1 AND producer=?2",
            rusqlite::params![target_name, producer],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(sqlite)?;
    let Some((generation, policy, epoch, revoked)) = row else {
        return Err(Failure::refused(
            "producer_missing",
            "no verifier producer is appointed under this name",
            "configure a producer for the selected target revision",
        ));
    };
    require_table(&snapshot, "local_target_revisions")?;
    let current: Option<(String, Option<String>, Option<Vec<u8>>)> = snapshot
        .connection()
        .query_row(
            "SELECT t.issuer,t.active_revision,r.body
             FROM local_targets t
             LEFT JOIN local_target_revisions r ON r.revision=t.active_revision
             WHERE t.target=?1",
            [target_name],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(sqlite)?;
    let Some((current_issuer, current_revision, revision_body)) = current else {
        return Err(Failure::refused(
            "target_missing",
            "target disappeared while verifier status was read",
            "inspect target status again",
        ));
    };
    if current_issuer != issuer {
        return Err(Failure::refused(
            "issuer_mismatch",
            "target issuer changed while verifier status was read",
            "inspect target status and use its current issuer label",
        ));
    }
    let selected_policy = match (current_revision.as_deref(), revision_body) {
        (None, None) => None,
        (Some(revision), Some(body)) => {
            let revision_id = parse_record(revision)?;
            let record = aethyme_contracts::experimental_v0::Record::decode(
                &body,
                &[&target::TARGET_REVISION_SCHEMA],
            )
            .map_err(|error| Failure::domain("corrupt_target", error.to_string()))?;
            if record.id() != revision_id || record.canonical_bytes() != body {
                return Err(Failure::domain(
                    "corrupt_target",
                    "selected revision record identity differs".into(),
                ));
            }
            let value: Value = serde_json::from_slice(&body)
                .map_err(|error| Failure::domain("corrupt_target", error.to_string()))?;
            if value["target"].as_str() != Some(target_name)
                || value["issuer"].as_str() != Some(issuer)
            {
                return Err(Failure::domain(
                    "corrupt_target",
                    "selected revision target binding differs".into(),
                ));
            }
            let spec: target::TargetSpec = serde_json::from_value(value["spec"].clone())
                .map_err(|error| Failure::domain("corrupt_target", error.to_string()))?;
            Some(spec.acceptance_policy)
        }
        _ => {
            return Err(Failure::domain(
                "corrupt_target",
                "selected target revision record is incomplete".into(),
            ));
        }
    };
    let authority = authority::inspect(&snapshot).map_err(authority_error)?;
    let witness_epoch = authority
        .witness
        .as_ref()
        .map(|witness| witness.epoch.as_str());
    let appointment_state = if revoked {
        "revoked"
    } else if authority.state != "active" || !authority.binding_matches {
        match authority.state {
            "frozen" => "authority_frozen",
            "drift" => "authority_drift",
            "unbound" | "witness_missing" => "authority_unavailable",
            _ => "authority_unavailable",
        }
    } else if witness_epoch != Some(epoch.as_str()) {
        "stale_epoch"
    } else if selected_policy.as_deref() != Some(policy.as_str()) {
        "stale_selected_policy"
    } else {
        "appointed_current"
    };
    Ok((
        json!({
            "schema":"aethyme.collab-verifier-status/experimental-v0",
            "target":target_name,
            "producer":producer,
            "generation":generation,
            "policy":policy,
            "appointed_epoch":epoch,
            "authority_state":authority.state,
            "authority_binding_matches":authority.binding_matches,
            "selected_revision":current_revision,
            "selected_acceptance_policy":selected_policy,
            "revoked":revoked,
            "appointment_state":appointment_state,
            "dispatch_authority_granted":false
        }),
        format!("producer {producer}: generation {generation}, appointment {appointment_state}\n"),
    ))
}

/// Revoke exactly the currently observed producer generation. Run this before
/// freezing project authority; a later generation is never guessed.
pub(in super::super) fn verifier_revoke(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(
        rest,
        &["--target", "--issuer", "--producer", "--generation"],
        &[],
    )?;
    let generation = flags
        .one("--generation")?
        .parse::<i64>()
        .map_err(|_| Failure::usage("--generation must be positive"))?;
    if generation < 1 {
        return Err(Failure::usage("--generation must be positive"));
    }
    let next_generation = generation
        .checked_add(1)
        .ok_or_else(|| Failure::usage("--generation is too large"))?;
    let mut store = open(root)?;
    let owner = existing_owner(&mut store, flags.one("--target")?, flags.one("--issuer")?)?;
    verifier::revoke(&mut store, &owner, flags.one("--producer")?, generation)
        .map_err(|e| Failure::domain("verifier_revocation", e.to_string()))?;
    Ok((
        json!({"schema":"aethyme.collab-verifier-revoke/experimental-v0","target":owner.target(),"producer":flags.one("--producer")?,"revoked_generation":generation,"next_generation":next_generation,"dispatch_started":false}),
        format!(
            "producer {} generation {generation} revoked; no dispatch started\n",
            flags.one("--producer")?
        ),
    ))
}
