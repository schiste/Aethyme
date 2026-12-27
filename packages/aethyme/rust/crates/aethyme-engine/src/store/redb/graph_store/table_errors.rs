//! Applying the durability of an index write.

use super::*;

impl From<redb::TableError> for GraphStoreError {
    fn from(e: redb::TableError) -> Self {
        Self::Db(e.into())
    }
}

impl From<redb::StorageError> for GraphStoreError {
    fn from(e: redb::StorageError) -> Self {
        Self::Db(e.into())
    }
}

impl From<redb::CommitError> for GraphStoreError {
    fn from(e: redb::CommitError) -> Self {
        Self::Db(e.into())
    }
}

impl From<redb::CompactionError> for GraphStoreError {
    fn from(e: redb::CompactionError) -> Self {
        Self::Db(e.into())
    }
}
