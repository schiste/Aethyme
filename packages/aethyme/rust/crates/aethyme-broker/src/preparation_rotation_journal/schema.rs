//! Creating and migrating the schema.

use super::*;

pub(super) fn validate_schema_before_writer(connection: &Connection) -> io::Result<()> {
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(sqlite_error)?;
    if version == SCHEMA_VERSION || version == 2 {
        if ensure_schema(connection, false)? {
            return Ok(());
        }
        return Err(invalid_data("rotation journal schema is unsupported"));
    }
    if version != 0 {
        return Err(invalid_data(
            "rotation journal schema version is unsupported",
        ));
    }
    let tables: i64 = connection
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%'",
            [],
            |row| row.get(0),
        )
        .map_err(sqlite_error)?;
    if tables != 0 {
        return Err(invalid_data("unversioned rotation journal is not empty"));
    }
    Ok(())
}

pub(super) fn ensure_schema(connection: &Connection, create: bool) -> io::Result<bool> {
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(sqlite_error)?;
    if version == SCHEMA_VERSION || version == 2 {
        let roots: bool = connection
            .query_row(
                "SELECT 1 FROM sqlite_schema WHERE type='table' AND name='rotation_root'",
                [],
                |_| Ok(true),
            )
            .optional()
            .map_err(sqlite_error)?
            .unwrap_or(false);
        let debts: bool = connection
            .query_row(
                "SELECT 1 FROM sqlite_schema WHERE type='table' AND name='rotation_debt'",
                [],
                |_| Ok(true),
            )
            .optional()
            .map_err(sqlite_error)?
            .unwrap_or(false);
        if !roots || !debts {
            return Err(invalid_data("rotation journal schema is incomplete"));
        }
        connection
            .prepare("SELECT lap_state FROM rotation_root LIMIT 0")
            .map_err(sqlite_error)?;
        if version == SCHEMA_VERSION {
            connection
                .prepare(
                    "SELECT root_path, repository, payload, protocol_version, \
                     fresh_store_identity FROM rotation_debt LIMIT 0",
                )
                .map_err(sqlite_error)?;
        } else {
            connection
                .prepare("SELECT root_path, repository, payload FROM rotation_debt LIMIT 0")
                .map_err(sqlite_error)?;
        }
        return Ok(true);
    }
    if version != 0 || !create {
        return Ok(false);
    }
    let tables: i64 = connection
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%'",
            [],
            |row| row.get(0),
        )
        .map_err(sqlite_error)?;
    if tables != 0 {
        return Err(invalid_data("unversioned rotation journal is not empty"));
    }
    let transaction = connection.unchecked_transaction().map_err(sqlite_error)?;
    transaction
        .execute_batch(
            "CREATE TABLE rotation_root(
                root_path BLOB PRIMARY KEY NOT NULL CHECK(length(root_path) BETWEEN 1 AND 4096),
                root_identity BLOB NOT NULL CHECK(length(root_identity) BETWEEN 1 AND 512),
                generation INTEGER NOT NULL CHECK(generation >= 0),
                completed_generation INTEGER NOT NULL CHECK(completed_generation >= 0 AND completed_generation <= generation),
                lap_generation INTEGER NOT NULL CHECK(lap_generation >= 0 AND lap_generation <= generation),
                cursor BLOB,
                lap_incomplete INTEGER NOT NULL CHECK(lap_incomplete IN (0,1)),
                lap_state INTEGER NOT NULL CHECK(lap_state IN (0,1,2))
             ) WITHOUT ROWID;
             CREATE TABLE rotation_debt(
                root_path BLOB NOT NULL REFERENCES rotation_root(root_path) ON DELETE CASCADE,
                repository TEXT NOT NULL CHECK(length(repository)=64),
                payload BLOB NOT NULL CHECK(length(payload) BETWEEN 1 AND 8192),
                protocol_version INTEGER NOT NULL CHECK(protocol_version IN (2,3)),
                fresh_store_identity BLOB CHECK(\
                    fresh_store_identity IS NULL OR \
                    length(fresh_store_identity) BETWEEN 1 AND 512\
                ),
                PRIMARY KEY(root_path, repository)
             ) WITHOUT ROWID;
             PRAGMA user_version=3;",
        )
        .map_err(sqlite_error)?;
    transaction.commit().map_err(sqlite_error)?;
    Ok(true)
}

pub(super) fn ensure_writer_schema(connection: &mut Connection) -> io::Result<()> {
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(sqlite_error)?;
    if version == 2 {
        migrate_v2_schema(connection)?;
    }
    if ensure_schema(connection, true)? {
        Ok(())
    } else {
        Err(invalid_data(
            "rotation journal schema version is unsupported",
        ))
    }
}

fn migrate_v2_schema(connection: &mut Connection) -> io::Result<()> {
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite_error)?;
    let version: i64 = transaction
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(sqlite_error)?;
    match version {
        2 => {
            if !ensure_schema(&transaction, false)? {
                return Err(invalid_data("rotation journal schema is unsupported"));
            }
            transaction
                .execute_batch(
                    "ALTER TABLE rotation_debt ADD COLUMN protocol_version INTEGER NOT NULL \
                         DEFAULT 2 CHECK(protocol_version IN (2,3)); \
                     ALTER TABLE rotation_debt ADD COLUMN fresh_store_identity BLOB \
                         CHECK(fresh_store_identity IS NULL OR \
                               length(fresh_store_identity) BETWEEN 1 AND 512); \
                     PRAGMA user_version=3;",
                )
                .map_err(sqlite_error)?;
        }
        SCHEMA_VERSION => {
            if !ensure_schema(&transaction, false)? {
                return Err(invalid_data("rotation journal schema is unsupported"));
            }
        }
        _ => return Err(invalid_data("rotation journal schema is unsupported")),
    }
    transaction.commit().map_err(sqlite_error)?;
    if !ensure_schema(connection, false)? {
        return Err(invalid_data("rotation journal migration did not complete"));
    }
    Ok(())
}
