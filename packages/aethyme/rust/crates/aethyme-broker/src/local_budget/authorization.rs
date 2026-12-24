//! Configuring a project and authorizing an objective.

use super::*;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProjectRecord {
    pub(super) issuer: String,
    pub(super) kind: String,
    pub(super) policy: ProjectPolicy,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ObjectiveRecord {
    pub(super) issuer: String,
    pub(super) kind: String,
    pub(super) objective: String,
    pub(super) project_policy: String,
    pub(super) cap: Units,
}

pub(super) fn project(
    conn: &Connection,
    issuer: &str,
) -> Result<(RecordId, ProjectPolicy), BudgetError> {
    let (key, body, appointed): (String, Vec<u8>, String) = conn
        .query_row(
            "SELECT policy,body,issuer FROM local_budget_project WHERE singleton=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or(BudgetError::Missing)?;
    let spec: ProjectRecord = decode(&key, &body)?;
    spec.policy.validate()?;
    if spec.kind != "project" || spec.issuer != issuer || appointed != issuer {
        return Err(BudgetError::Invalid("project issuer".into()));
    }
    Ok((id(&key)?, spec.policy))
}

pub(super) fn objective(
    conn: &Connection,
    issuer: &str,
    auth: &str,
    project_id: &RecordId,
) -> Result<(RecordId, Units), BudgetError> {
    let (key, body, appointed): (String, Vec<u8>, String) = conn
        .query_row(
            "SELECT policy,body,issuer FROM local_budget_objectives WHERE objective=?1",
            [auth],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or(BudgetError::Missing)?;
    let spec: ObjectiveRecord = decode(&key, &body)?;
    spec.cap.validate()?;
    if spec.kind != "objective"
        || spec.issuer != issuer
        || appointed != issuer
        || spec.objective != auth
        || spec.project_policy != project_id.as_str()
    {
        return Err(BudgetError::Invalid("objective authority".into()));
    }
    Ok((id(&key)?, spec.cap))
}

/// Appoint one project budget issuer with immutable caps and protected lanes.
/// Project aggregate limits remain necessary even for fresh objective IDs.
pub fn configure_project(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    policy: ProjectPolicy,
) -> Result<RecordId, BudgetError> {
    let _authority = target::authorize(store, owner)?;
    target::authorize(store, owner)?;
    policy.validate()?;
    let r = record(&ProjectRecord {
        issuer: owner.issuer().into(),
        kind: "project".into(),
        policy,
    })?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let existing: Option<String> = tx
        .query_row(
            "SELECT policy FROM local_budget_project WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(existing) = existing {
        if existing != r.id().as_str() {
            return Err(BudgetError::Immutable);
        }
    } else {
        tx.execute(
            "INSERT INTO local_budget_project(singleton,issuer,policy,body) VALUES(1,?1,?2,?3)",
            params![owner.issuer(), r.id().as_str(), r.canonical_bytes()],
        )?;
    }
    tx.commit()?;
    Ok(r.id())
}

/// A stable objective lineage. Calling this again cannot replenish its cap.
pub fn authorize_objective(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    cap: Units,
) -> Result<RecordId, BudgetError> {
    let _authority = target::authorize(store, owner)?;
    target::authorize(store, owner)?;
    cap.validate()?;
    let state = target::status(store, owner.target())?;
    let revision =
        target::load_revision(store, state.revision.as_ref().ok_or(TargetError::Missing)?)?;
    let (p, policy) = project(store.read_connection(), owner.issuer())?;
    if cap.zero() || !cap.within(policy.cap) {
        return Err(BudgetError::Invalid("objective cap".into()));
    }
    let auth = &revision.spec.objective_authorization;
    let r = record(&ObjectiveRecord {
        issuer: owner.issuer().into(),
        kind: "objective".into(),
        objective: auth.clone(),
        project_policy: p.to_string(),
        cap,
    })?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    guard(&tx, owner, revision.id.as_str(), state.version)?;
    let existing: Option<String> = tx
        .query_row(
            "SELECT policy FROM local_budget_objectives WHERE objective=?1",
            [auth],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(existing) = existing {
        if existing != r.id().as_str() {
            return Err(BudgetError::Immutable);
        }
    } else {
        tx.execute(
            "INSERT INTO local_budget_objectives(objective,issuer,policy,body) VALUES(?1,?2,?3,?4)",
            params![auth, owner.issuer(), r.id().as_str(), r.canonical_bytes()],
        )?;
    }
    tx.commit()?;
    Ok(r.id())
}
