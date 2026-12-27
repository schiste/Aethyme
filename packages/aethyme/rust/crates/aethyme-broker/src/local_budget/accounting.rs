//! Summing charges over the rows.

use super::*;

pub(super) fn rows(
    conn: &Connection,
    sql: &str,
    args: &[&str],
) -> Result<Vec<Reservation>, BudgetError> {
    let keys: Vec<String> = conn
        .prepare(sql)?
        .query_map(rusqlite::params_from_iter(args.iter()), |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    keys.into_iter()
        .map(|k| load_conn(conn, &id(&k)?))
        .collect()
}

pub(super) fn charge(r: &Reservation) -> Units {
    if r.state.held() { r.allocated } else { r.spent }
}

pub(super) fn sum(items: impl IntoIterator<Item = Units>) -> Result<Units, BudgetError> {
    items.into_iter().try_fold(Units::default(), Units::add)
}

pub(super) fn guard(
    conn: &Connection,
    owner: &ControllerOwner,
    revision: &str,
    version: i64,
) -> Result<(), BudgetError> {
    let valid:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM local_targets WHERE target=?1 AND issuer=?2 AND active_revision=?3 AND version=?4)",params![owner.target(),owner.issuer(),revision,version],|r|r.get(0))?;
    if !valid {
        return Err(BudgetError::Stale);
    }
    Ok(())
}
