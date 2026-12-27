//! Apply pending migrations.

use super::*;

pub(crate) fn current_version(conn: &Connection) -> Result<i64, BrokerError> {
    if !table_exists(conn, "meta")? {
        return Ok(0);
    }
    let (found, minimum) = compatibility::read_markers(conn)?;
    if let Some(minimum) = minimum {
        if found <= SCHEMA_VERSION && minimum > SCHEMA_VERSION {
            return Err(BrokerError::SchemaTooNew {
                found: minimum,
                supported: SCHEMA_VERSION,
            });
        }
        if minimum > found {
            return Err(BrokerError::InvalidSchemaMetadata(
                "min_compatible_schema".into(),
            ));
        }
    }
    Ok(found)
}

fn migration_version(conn: &Connection) -> Result<i64, BrokerError> {
    let found = current_version(conn)?;
    if found > SCHEMA_VERSION && !newer_schema_is_compatible(conn, found)? {
        return Err(BrokerError::SchemaTooNew {
            found,
            supported: SCHEMA_VERSION,
        });
    }
    Ok(found)
}

/// Apply pending migrations. Called on every open; cheap when current.
///
/// Concurrency: several CLI processes may open a fresh database at the
/// same moment. The version check is therefore repeated *inside* each
/// `BEGIN IMMEDIATE` transaction — the write lock serializes racers, and
/// the loser re-reads the version and skips work the winner already did.
pub fn migrate(conn: &Connection) -> Result<(), BrokerError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
    )?;

    let found = migration_version(conn)?;
    if found > SCHEMA_VERSION {
        return Ok(());
    }
    if found == SCHEMA_VERSION {
        repair_recorded_migrations(conn)?;
        record_min_compatible_schema(conn)?;
        return Ok(());
    }

    for (index, sql) in MIGRATIONS.iter().enumerate() {
        let version = (index + 1) as i64;
        // One transaction per migration so a crash leaves a consistent,
        // resumable state.
        // A failed COMMIT can leave SQLite in a transaction. The guard
        // rolls it back on drop, including errors from the locked recheck.
        let tx =
            rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
        if migration_version(&tx)? < version {
            if !column_migration_already_applied(&tx, version)? {
                tx.execute_batch(sql)?;
            }
            tx.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [version.to_string()],
            )?;
            if let Some(minimum) = compatibility_floor_for_migration(version) {
                record_min_compatible_schema_floor(&tx, minimum)?;
            }
        }
        tx.commit()?;
    }
    if migration_version(conn)? > SCHEMA_VERSION {
        return Ok(());
    }
    repair_recorded_migrations(conn)?;
    record_min_compatible_schema(conn)?;
    Ok(())
}
