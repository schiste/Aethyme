//! The row of one cache root.

use super::*;

pub(super) fn ensure_root(
    transaction: &rusqlite::Transaction<'_>,
    root: &[u8],
    root_identity: &[u8],
) -> io::Result<u64> {
    let existing: Option<RotationRootRow> = transaction
        .query_row(
            "SELECT root_identity, generation, completed_generation, lap_generation, cursor, lap_incomplete, lap_state \
             FROM rotation_root WHERE root_path=?1",
            params![root],
            |row| {
                Ok(RotationRootRow {
                    root_identity: row.get(0)?,
                    generation: row.get(1)?,
                    completed_generation: row.get(2)?,
                    lap_generation: row.get(3)?,
                    cursor: row.get(4)?,
                    lap_incomplete: row.get(5)?,
                    lap_state: row.get(6)?,
                })
            },
        )
        .optional()
        .map_err(sqlite_error)?;
    match existing {
        Some(existing) if existing.root_identity == root_identity => {
            validate_root_row(&existing)?;
            u64::try_from(existing.generation)
                .map_err(|_| invalid_data("negative rotation generation"))
        }
        Some(existing) => {
            validate_root_row(&existing)?;
            let count: i64 = transaction
                .query_row(
                    "SELECT count(*) FROM rotation_debt WHERE root_path=?1",
                    params![root],
                    |row| row.get(0),
                )
                .map_err(sqlite_error)?;
            if count != 0
                || existing.generation != existing.completed_generation
                || existing.lap_generation != existing.generation
                || existing.cursor.is_some()
                || existing.lap_incomplete != 0
                || existing.lap_state != LAP_IDLE
            {
                return Err(invalid_data(
                    "preparation cache root changed with rotation debt pending",
                ));
            }
            transaction
                .execute(
                    "UPDATE rotation_root SET root_identity=?2, generation=0, \
                     completed_generation=0, lap_generation=0, cursor=NULL, lap_incomplete=0, lap_state=?3 \
                     WHERE root_path=?1",
                    params![root, root_identity, LAP_IDLE],
                )
                .map_err(sqlite_error)?;
            Ok(0)
        }
        None => {
            if root_has_debt_rows(transaction, root)? {
                return Err(invalid_data(
                    "rotation debt rows exist without a root journal record",
                ));
            }
            let roots: i64 = transaction
                .query_row("SELECT count(*) FROM rotation_root", [], |row| row.get(0))
                .map_err(sqlite_error)?;
            if roots >= MAX_ROOT_ROWS {
                return Err(invalid_data("rotation journal root cap is reached"));
            }
            transaction
                .execute(
                    "INSERT INTO rotation_root(root_path, root_identity, generation, \
                     completed_generation, lap_generation, cursor, lap_incomplete, lap_state) \
                     VALUES (?1, ?2, 0, 0, 0, NULL, 0, ?3)",
                    params![root, root_identity, LAP_IDLE],
                )
                .map_err(sqlite_error)?;
            Ok(0)
        }
    }
}
