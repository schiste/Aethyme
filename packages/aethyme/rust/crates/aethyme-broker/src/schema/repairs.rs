//! Re-apply recorded migrations whose objects are missing.

use super::*;

/// `sql` with every `CREATE TABLE` / `CREATE INDEX` made `IF NOT EXISTS`.
pub(super) fn idempotent_creates(sql: &str) -> String {
    sql.replace("CREATE TABLE IF NOT EXISTS ", "CREATE TABLE ")
        .replace("CREATE UNIQUE INDEX IF NOT EXISTS ", "CREATE UNIQUE INDEX ")
        .replace("CREATE INDEX IF NOT EXISTS ", "CREATE INDEX ")
        .replace("CREATE TABLE ", "CREATE TABLE IF NOT EXISTS ")
        .replace("CREATE UNIQUE INDEX ", "CREATE UNIQUE INDEX IF NOT EXISTS ")
        .replace("CREATE INDEX ", "CREATE INDEX IF NOT EXISTS ")
}

/// Whether the column-only migration `version` has nothing left to add.
pub(super) fn column_migration_already_applied(
    conn: &Connection,
    version: i64,
) -> Result<bool, BrokerError> {
    let Some((_, columns)) = COLUMN_ONLY_MIGRATIONS.iter().find(|(v, _)| *v == version) else {
        return Ok(false);
    };
    for (table, column) in *columns {
        if !column_exists(conn, table, column)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Objects a recorded migration should have created but the database lacks.
fn missing_recorded_objects(conn: &Connection, version: i64) -> Result<bool, BrokerError> {
    for (v, _, tables) in TABLE_MIGRATIONS {
        if version >= *v {
            for table in *tables {
                if !table_exists(conn, table)? {
                    return Ok(true);
                }
            }
        }
    }
    for (v, _, triggers) in TRIGGER_MIGRATIONS {
        if version >= *v {
            for trigger in *triggers {
                if !trigger_exists(conn, trigger)? {
                    return Ok(true);
                }
            }
        }
    }
    for (v, _, indexes) in INDEX_REPAIRS {
        if version >= *v {
            for index in *indexes {
                if !index_exists(conn, index)? {
                    return Ok(true);
                }
            }
        }
    }
    for (v, columns) in COLUMN_ONLY_MIGRATIONS {
        if version >= *v {
            for (table, column) in *columns {
                if !column_exists(conn, table, column)? {
                    return Ok(true);
                }
            }
        }
    }
    for (v, table, column, _) in COLUMN_REPAIRS {
        if version >= *v && !column_exists(conn, table, column)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Re-create the objects of recorded migrations that the database lacks.
/// Checks without a lock first, so a current database pays two cheap reads.
pub(super) fn repair_recorded_migrations(conn: &Connection) -> Result<(), BrokerError> {
    let version = current_version(conn)?;
    if !missing_recorded_objects(conn, version)? {
        return Ok(());
    }
    conn.execute_batch("BEGIN IMMEDIATE")?;
    let repaired = (|| -> Result<(), BrokerError> {
        let version = current_version(conn)?;
        for (v, sql, _) in TABLE_MIGRATIONS {
            if version >= *v {
                conn.execute_batch(&idempotent_creates(sql))?;
            }
        }
        // Repair tables before their additive columns: an older recorded
        // migration can have lost a table that a later column migration
        // extends (for example, v63's guarded_exec_receipts.boot_id).
        for (v, columns) in COLUMN_ONLY_MIGRATIONS {
            if version >= *v {
                for (table, column) in *columns {
                    if !column_exists(conn, table, column)? {
                        let definition = COLUMN_REPAIRS
                            .iter()
                            .find(|(repair_version, repair_table, repair_column, _)| {
                                repair_version == v
                                    && repair_table == table
                                    && repair_column == column
                            })
                            .map(|(_, _, _, definition)| *definition)
                            .unwrap_or("TEXT");
                        conn.execute_batch(&format!(
                            "ALTER TABLE {table} ADD COLUMN {column} {definition}"
                        ))?;
                    }
                }
            }
        }
        for (v, sql, _) in TRIGGER_MIGRATIONS {
            if version >= *v {
                conn.execute_batch(sql)?;
            }
        }
        for (v, sql, _) in INDEX_REPAIRS {
            if version >= *v {
                conn.execute_batch(sql)?;
            }
        }
        for (v, table, column, definition) in COLUMN_REPAIRS {
            if version >= *v && !column_exists(conn, table, column)? {
                conn.execute_batch(&format!(
                    "ALTER TABLE {table} ADD COLUMN {column} {definition}"
                ))?;
            }
        }
        Ok(())
    })();
    match repaired {
        Ok(()) => conn.execute_batch("COMMIT")?,
        Err(err) => {
            // Report the repair error unless the rollback itself fails.
            return conn
                .execute_batch("ROLLBACK")
                .map_err(BrokerError::from)
                .and(Err(err));
        }
    }
    Ok(())
}
