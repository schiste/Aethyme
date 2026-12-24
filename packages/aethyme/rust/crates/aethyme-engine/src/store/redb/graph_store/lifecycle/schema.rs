//! Creating and verifying the schema.

use super::*;

pub(in crate::store::redb::graph_store) fn ensure_schema(
    db: &Database,
) -> Result<(), GraphStoreError> {
    let txn = db.begin_write()?;
    {
        // Schema-version check: read existing into an owned [u8;4], release
        // the borrow, then write only if absent.
        let mut meta = txn.open_table(META)?;
        let existing: Option<[u8; 4]> = match meta.get(META_KEY_SCHEMA_VERSION)? {
            Some(v) => {
                let bytes = v.value();
                if bytes.len() != 4 {
                    return Err(GraphStoreError::SchemaMismatch {
                        found: 0,
                        expected: SCHEMA_VERSION,
                    });
                }
                Some(bytes.try_into().unwrap())
            }
            None => None,
        };
        match existing {
            Some(buf) => {
                let found = u32::from_le_bytes(buf);
                if found != SCHEMA_VERSION {
                    return Err(GraphStoreError::SchemaMismatch {
                        found,
                        expected: SCHEMA_VERSION,
                    });
                }
            }
            None => {
                meta.insert(META_KEY_SCHEMA_VERSION, &SCHEMA_VERSION.to_le_bytes()[..])?;
            }
        }
        // Touch every table so they exist on a fresh DB.
        let _ = txn.open_table(REPOSITORIES)?;
        let _ = txn.open_table(DIRECTORIES)?;
        let _ = txn.open_table(FILES)?;
        let _ = txn.open_table(AREAS)?;
        let _ = txn.open_table(FUNCTIONS)?;
        let _ = txn.open_table(CLASSES)?;
        let _ = txn.open_table(DOCS)?;
        let _ = txn.open_table(CONFIGS)?;
        let _ = txn.open_table(SURFACES)?;
        let _ = txn.open_table(UNRESOLVED)?;
        let _ = txn.open_multimap_table(EDGES_OUT)?;
        let _ = txn.open_multimap_table(EDGES_IN)?;
        let _ = txn.open_multimap_table(EDGES_BY_KIND)?;
        let _ = txn.open_multimap_table(FUNCTIONS_BY_PATH)?;
        let _ = txn.open_multimap_table(NODES_BY_PATH)?;
        let _ = txn.open_multimap_table(SYMBOL_BY_NAME)?;
        let _ = txn.open_multimap_table(SYMBOL_BY_COMPONENT)?;
        let _ = txn.open_multimap_table(SYMBOL_BY_PATH_COMPONENT)?;
        let _ = txn.open_multimap_table(RISK_FLAGS)?;
    }
    txn.commit()?;
    Ok(())
}

pub(in crate::store::redb::graph_store) fn verify_schema_read_only(
    db: &ReadOnlyDatabase,
) -> Result<(), GraphStoreError> {
    let txn = db.begin_read()?;
    {
        let meta = txn.open_table(META)?;
        let value = meta
            .get(META_KEY_SCHEMA_VERSION)?
            .ok_or(GraphStoreError::SchemaMismatch {
                found: 0,
                expected: SCHEMA_VERSION,
            })?;
        let bytes = value.value();
        if bytes.len() != 4 {
            return Err(GraphStoreError::SchemaMismatch {
                found: 0,
                expected: SCHEMA_VERSION,
            });
        }
        let found = u32::from_le_bytes(bytes.try_into().unwrap());
        if found != SCHEMA_VERSION {
            return Err(GraphStoreError::SchemaMismatch {
                found,
                expected: SCHEMA_VERSION,
            });
        }

        // Query commands expect the same tables as the writable store. Read-only
        // open validates the materialized store instead of creating anything.
        let _ = txn.open_table(REPOSITORIES)?;
        let _ = txn.open_table(DIRECTORIES)?;
        let _ = txn.open_table(FILES)?;
        let _ = txn.open_table(AREAS)?;
        let _ = txn.open_table(FUNCTIONS)?;
        let _ = txn.open_table(CLASSES)?;
        let _ = txn.open_table(DOCS)?;
        let _ = txn.open_table(CONFIGS)?;
        let _ = txn.open_table(SURFACES)?;
        let _ = txn.open_table(UNRESOLVED)?;
        let _ = txn.open_multimap_table(EDGES_OUT)?;
        let _ = txn.open_multimap_table(EDGES_IN)?;
        let _ = txn.open_multimap_table(EDGES_BY_KIND)?;
        let _ = txn.open_multimap_table(FUNCTIONS_BY_PATH)?;
        let _ = txn.open_multimap_table(NODES_BY_PATH)?;
        let _ = txn.open_multimap_table(SYMBOL_BY_NAME)?;
        let _ = txn.open_multimap_table(SYMBOL_BY_COMPONENT)?;
        let _ = txn.open_multimap_table(SYMBOL_BY_PATH_COMPONENT)?;
        let _ = txn.open_multimap_table(RISK_FLAGS)?;
    }
    Ok(())
}
