//! The budget status report.

use super::*;

pub const STATUS_RESERVATION_LIMIT: i64 = 500;

const STATUS_ROOT_LIMIT: usize = 100_000;

const STATUS_OBJECTIVE_LIMIT: usize = 4096;

fn reservation_status(reservation: &Reservation) -> ReservationStatus {
    ReservationStatus {
        id: reservation.id.as_str().into(),
        root: reservation.root.as_str().into(),
        parent: reservation.spec.parent.clone(),
        target: reservation.spec.target.clone(),
        revision: reservation.spec.revision.clone(),
        wave: reservation.spec.wave.clone(),
        objective: reservation.spec.objective.clone(),
        nonce: reservation.spec.request.nonce.clone(),
        recipe: reservation.spec.request.recipe.clone(),
        kind: reservation.spec.request.kind,
        deadline_ms: reservation.spec.request.deadline_ms,
        phase: reservation.state,
        allocated: reservation.allocated,
        charged: charge(reservation),
        spent: reservation.spent,
        attempts: reservation.attempts,
        max_attempts: reservation.spec.request.max_attempts,
        version: reservation.version,
        observed_overrun: reservation.observed_overrun,
        receipt: reservation
            .receipt
            .as_ref()
            .map(|receipt| receipt.as_str().into()),
    }
}

/// Read the immutable project/objective budgets and bounded reservation
/// history. This remains a metadata-only report after authority is frozen,
/// but the sensitive-response tombstone always blocks it. `reservation`
/// optionally requests one exact row outside the newest 500-row page.
pub fn status(
    store: &CollaborationStore,
    target_name: &str,
    issuer: &str,
    reservation: Option<&RecordId>,
    nonce: Option<&str>,
) -> Result<BudgetStatus, BudgetError> {
    if reservation.is_some() && nonce.is_some() {
        return Err(BudgetError::Invalid(
            "reservation and nonce lookups are mutually exclusive".into(),
        ));
    }
    if let Some(nonce) = nonce {
        id(nonce)?;
    }
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let actual_issuer: Option<String> = store
        .read_connection()
        .query_row(
            "SELECT issuer FROM local_targets WHERE target=?1",
            [target_name],
            |row| row.get(0),
        )
        .optional()?;
    if actual_issuer.as_deref() != Some(issuer) {
        return Err(BudgetError::Target(if actual_issuer.is_none() {
            TargetError::Missing
        } else {
            TargetError::Unauthorized
        }));
    }

    let (project_id, project_policy) = project(store.read_connection(), issuer)?;
    let target_status = target::status(store, target_name)?;
    let current_revision = target_status
        .revision
        .as_ref()
        .map(|revision| target::load_revision(store, revision))
        .transpose()?;
    if current_revision
        .as_ref()
        .is_some_and(|revision| revision.target != target_name || revision.issuer != issuer)
    {
        return Err(BudgetError::Invalid(
            "selected target revision binding".into(),
        ));
    }
    let objective_authorization = current_revision
        .as_ref()
        .map(|revision| revision.spec.objective_authorization.clone());

    let root_count: i64 = store.read_connection().query_row(
        "SELECT count(*) FROM local_budget_reservations WHERE parent IS NULL",
        [],
        |row| row.get(0),
    )?;
    if root_count < 0 || root_count as usize > STATUS_ROOT_LIMIT {
        return Err(BudgetError::Invalid("root reservation status bound".into()));
    }
    let roots = rows(
        store.read_connection(),
        "SELECT reservation FROM local_budget_reservations WHERE parent IS NULL ORDER BY rowid",
        &[],
    )?;
    let project_root_charged = sum(roots.iter().map(charge))?;
    let mut objective_charges = BTreeMap::<String, Units>::new();
    for root in &roots {
        let current = objective_charges
            .get(&root.spec.objective)
            .copied()
            .unwrap_or_default();
        objective_charges.insert(root.spec.objective.clone(), current.add(charge(root))?);
    }

    let objective_count: i64 = store.read_connection().query_row(
        "SELECT count(*) FROM local_budget_objectives",
        [],
        |row| row.get(0),
    )?;
    if objective_count < 0 || objective_count as usize > STATUS_OBJECTIVE_LIMIT {
        return Err(BudgetError::Invalid("objective status bound".into()));
    }
    let objective_rows: Vec<(String, String, Vec<u8>, String)> = store
        .read_connection()
        .prepare(
            "SELECT objective,policy,body,issuer FROM local_budget_objectives ORDER BY objective",
        )?
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<Result<_, _>>()?;
    let mut objectives = Vec::with_capacity(objective_rows.len());
    for (authorization, key, body, appointed) in objective_rows {
        let decoded: ObjectiveRecord = decode(&key, &body)?;
        if appointed != issuer || decoded.issuer != issuer || decoded.objective != authorization {
            return Err(BudgetError::Invalid("objective status binding".into()));
        }
        let (objective_id, cap) =
            objective(store.read_connection(), issuer, &authorization, &project_id)?;
        if objective_id.as_str() != key || decoded.cap != cap {
            return Err(BudgetError::Invalid("objective status identity".into()));
        }
        objectives.push(ObjectiveStatus {
            authorization: authorization.clone(),
            policy: objective_id.as_str().into(),
            cap,
            root_charged: objective_charges
                .get(&authorization)
                .copied()
                .unwrap_or_default(),
        });
    }

    let reservation_count: i64 = store.read_connection().query_row(
        "SELECT count(*) FROM local_budget_reservations",
        [],
        |row| row.get(0),
    )?;
    if reservation_count < 0 {
        return Err(BudgetError::Invalid("reservation count".into()));
    }
    let keys: Vec<String> = store
        .read_connection()
        .prepare("SELECT reservation FROM local_budget_reservations ORDER BY rowid DESC LIMIT ?1")?
        .query_map([STATUS_RESERVATION_LIMIT], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let reservations = keys
        .iter()
        .map(|key| load(store, &id(key)?).map(|row| reservation_status(&row)))
        .collect::<Result<Vec<_>, _>>()?;
    let selected_reservation = reservation
        .map(|key| load(store, key))
        .transpose()?
        .map(|row| {
            if row.spec.issuer != issuer {
                return Err(BudgetError::Invalid("selected reservation issuer".into()));
            }
            Ok(reservation_status(&row))
        })
        .transpose()?;

    let nonce_lookup = if let Some(nonce) = nonce {
        let keys: Vec<String> = store
            .read_connection()
            .prepare(
                "SELECT reservation FROM local_budget_reservations WHERE nonce=?1 AND target=?2 ORDER BY rowid LIMIT 2",
            )?
            .query_map(params![nonce, target_name], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let reservations = keys
            .iter()
            .map(|key| load(store, &id(key)?))
            .collect::<Result<Vec<_>, _>>()?;
        if reservations.iter().any(|row| {
            row.spec.target != target_name
                || row.spec.issuer != issuer
                || row.spec.request.nonce != nonce
        }) {
            return Err(BudgetError::Invalid("nonce lookup binding".into()));
        }
        let outcome = nonce_lookup_outcome(reservations.len());
        let matches = reservations.iter().map(reservation_status).collect();
        Some(NonceLookupStatus {
            nonce: nonce.into(),
            outcome,
            matches,
        })
    } else {
        None
    };

    Ok(BudgetStatus {
        target: target_name.into(),
        issuer: issuer.into(),
        revision: target_status
            .revision
            .map(|revision| revision.as_str().into()),
        objective_authorization,
        project_policy: project_id.as_str().into(),
        project: project_policy,
        project_root_charged,
        objectives,
        reservations,
        reservation_count: reservation_count as u64,
        reservations_truncated: reservation_count > STATUS_RESERVATION_LIMIT,
        selected_reservation,
        nonce_lookup,
    })
}
