//! Applying the durability of an index write.

use super::*;

impl From<std::io::Error> for GraphStoreError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<redb::Error> for GraphStoreError {
    fn from(e: redb::Error) -> Self {
        Self::Db(e)
    }
}

impl From<redb::DatabaseError> for GraphStoreError {
    fn from(e: redb::DatabaseError) -> Self {
        Self::Db(e.into())
    }
}

impl From<redb::TransactionError> for GraphStoreError {
    fn from(e: redb::TransactionError) -> Self {
        Self::Db(e.into())
    }
}
