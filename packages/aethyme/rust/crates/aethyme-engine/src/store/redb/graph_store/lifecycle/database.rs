//! Creating and verifying the schema.

use super::*;

pub(in crate::store::redb::graph_store) fn open_or_create_database(
    db_path: &Path,
) -> Result<Database, GraphStoreError> {
    match Database::create(db_path) {
        Ok(db) => Ok(db),
        Err(redb::DatabaseError::UpgradeRequired(found)) => {
            Err(GraphStoreError::IncompatibleRedbFileFormat {
                path: db_path.to_path_buf(),
                found,
            })
        }
        Err(e) => Err(e.into()),
    }
}

pub(in crate::store::redb::graph_store) fn open_read_only_database(
    db_path: &Path,
) -> Result<ReadOnlyDatabase, GraphStoreError> {
    if !db_path.exists() {
        return Err(GraphStoreError::MissingGraphStore {
            path: db_path.to_path_buf(),
        });
    }
    match ReadOnlyDatabase::open(db_path) {
        Ok(db) => Ok(db),
        Err(redb::DatabaseError::UpgradeRequired(found)) => {
            Err(GraphStoreError::IncompatibleRedbFileFormat {
                path: db_path.to_path_buf(),
                found,
            })
        }
        Err(e) => Err(e.into()),
    }
}
