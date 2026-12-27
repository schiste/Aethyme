//! The database rows a purge covers.

use super::*;

pub(super) fn database_inventory(
    store: &CollaborationStore,
) -> Result<Vec<DatabaseItem>, SensitiveError> {
    const PRESERVED_TABLES: &[&str] = &[
        "meta",
        "local_authority_state",
        "local_sensitive_incidents",
        "local_sensitive_items",
        "local_sensitive_residuals",
        "local_sensitive_exports",
        "local_sensitive_table_inventory",
    ];
    let connection = store.read_connection();
    let mut statement = connection.prepare(
        "SELECT name FROM sqlite_master
         WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )?;
    let names = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(statement);

    let mut inventory = Vec::new();
    for table_name in names {
        if PRESERVED_TABLES.contains(&table_name.as_str()) {
            continue;
        }
        let mut columns_statement = connection.prepare(&format!(
            "PRAGMA table_info({})",
            quote_identifier(&table_name)
        ))?;
        let columns = columns_statement
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(columns_statement);
        if columns.is_empty() {
            return Err(SensitiveError::Invalid(format!(
                "managed database table has no columns: {table_name}"
            )));
        }

        let sql = format!("SELECT * FROM {}", quote_identifier(&table_name));
        let mut rows_statement = connection.prepare(&sql)?;
        let column_count = rows_statement.column_count();
        let mut rows = rows_statement.query([])?;
        let mut hasher = Sha256::new();
        hasher.update(b"aethyme-local-sensitive-table-v1\0");
        hasher.update((table_name.len() as u64).to_be_bytes());
        hasher.update(table_name.as_bytes());
        for column in &columns {
            hasher.update((column.len() as u64).to_be_bytes());
            hasher.update(column.as_bytes());
        }
        let mut row_count = 0u64;
        let mut bytes = 0u64;
        while let Some(row) = rows.next()? {
            row_count = row_count
                .checked_add(1)
                .ok_or_else(|| SensitiveError::Invalid("table row count overflow".into()))?;
            hasher.update([0xff]);
            for index in 0..column_count {
                use rusqlite::types::ValueRef;
                let value = row.get_ref(index)?;
                match value {
                    ValueRef::Null => hasher.update([0]),
                    ValueRef::Integer(value) => {
                        hasher.update([1]);
                        hasher.update(value.to_be_bytes());
                        bytes = bytes.checked_add(8).ok_or_else(|| {
                            SensitiveError::Invalid("table byte count overflow".into())
                        })?;
                    }
                    ValueRef::Real(value) => {
                        hasher.update([2]);
                        hasher.update(value.to_bits().to_be_bytes());
                        bytes = bytes.checked_add(8).ok_or_else(|| {
                            SensitiveError::Invalid("table byte count overflow".into())
                        })?;
                    }
                    ValueRef::Text(value) => {
                        hasher.update([3]);
                        hasher.update((value.len() as u64).to_be_bytes());
                        hasher.update(value);
                        bytes = bytes.checked_add(value.len() as u64).ok_or_else(|| {
                            SensitiveError::Invalid("table byte count overflow".into())
                        })?;
                    }
                    ValueRef::Blob(value) => {
                        hasher.update([4]);
                        hasher.update((value.len() as u64).to_be_bytes());
                        hasher.update(value);
                        bytes = bytes.checked_add(value.len() as u64).ok_or_else(|| {
                            SensitiveError::Invalid("table byte count overflow".into())
                        })?;
                    }
                }
            }
        }
        inventory.push(DatabaseItem {
            table_name,
            row_count,
            bytes,
            sha256: format!("sha256:{:x}", hasher.finalize()),
        });
    }
    Ok(inventory)
}

pub(super) fn inventory_digest(
    files: &[FileItem],
    tables: &[DatabaseItem],
    exports: &[ExportItem],
) -> String {
    let mut hash = Sha256::new();
    hash.update(b"aethyme-local-sensitive-inventory-v3\0");
    for item in files {
        hash.update([if is_directory_item(&item.relative_path) {
            b'g'
        } else {
            b'f'
        }]);
        hash.update((item.relative_path.len() as u64).to_be_bytes());
        hash.update(item.relative_path.as_bytes());
        hash.update(item.sha256.as_bytes());
        hash.update(item.bytes.to_be_bytes());
    }
    for item in tables {
        hash.update([b'd']);
        hash.update((item.table_name.len() as u64).to_be_bytes());
        hash.update(item.table_name.as_bytes());
        hash.update(item.sha256.as_bytes());
        hash.update(item.row_count.to_be_bytes());
        hash.update(item.bytes.to_be_bytes());
    }
    for item in exports {
        hash.update([b'e']);
        hash.update((item.path.len() as u64).to_be_bytes());
        hash.update(item.path.as_bytes());
        hash.update((item.kind.len() as u64).to_be_bytes());
        hash.update(item.kind.as_bytes());
        hash.update(item.sha256.as_bytes());
        hash.update(item.bytes.to_be_bytes());
        hash.update((item.state.len() as u64).to_be_bytes());
        hash.update(item.state.as_bytes());
    }
    format!("sha256:{:x}", hash.finalize())
}

pub(super) fn external_exports(
    store: &CollaborationStore,
    unknown: &mut Vec<String>,
) -> Result<Vec<ExportItem>, SensitiveError> {
    let connection = store.read_connection();
    let mut statement = connection.prepare(
        "SELECT path,kind,sha256,bytes,state FROM local_sensitive_exports ORDER BY path",
    )?;
    let mut exports = statement
        .query_map([], |row| {
            Ok(ExportItem {
                path: row.get(0)?,
                kind: row.get(1)?,
                sha256: row.get(2)?,
                bytes: nonnegative_u64(row, 3, "negative export byte count")?,
                state: row.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(statement);

    let marker = marker_path(store)?;
    let authority_dir = marker
        .parent()
        .ok_or_else(|| SensitiveError::Invalid("authority marker directory".into()))?;
    let history = authority_dir.join("history");
    let history_metadata = match fs::symlink_metadata(&history) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(exports),
        Err(error) => return Err(error.into()),
    };
    if history_metadata.file_type().is_symlink() || !history_metadata.is_dir() {
        unknown.push("<unclassified-authority-history-root>".into());
        return Ok(exports);
    }
    let entries = match fs::read_dir(&history) {
        Ok(entries) => entries.collect::<Result<Vec<_>, _>>()?,
        Err(error) => return Err(error.into()),
    };
    let known: BTreeSet<String> = exports.iter().map(|item| item.path.clone()).collect();
    for entry in entries {
        let path = entry.path();
        let Some(path_text) = path.to_str().map(str::to_owned) else {
            unknown.push("<non-utf8-authority-history-path>".into());
            continue;
        };
        if known.contains(&path_text) {
            continue;
        }
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.file_type().is_file() {
            unknown.push(format!(
                "<unclassified-authority-history:{}>",
                path.display()
            ));
            continue;
        }
        let (sha256, bytes) = hash_file(&path)?;
        exports.push(ExportItem {
            path: path_text,
            kind: "authority_history".into(),
            sha256,
            bytes,
            state: "present".into(),
        });
    }
    exports.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(exports)
}
