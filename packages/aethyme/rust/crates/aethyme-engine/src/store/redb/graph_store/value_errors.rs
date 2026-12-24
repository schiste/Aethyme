//! Applying the durability of an index write.

use super::*;

impl From<redb::SetDurabilityError> for GraphStoreError {
    fn from(e: redb::SetDurabilityError) -> Self {
        Self::Db(e.into())
    }
}

impl From<bincode::Error> for GraphStoreError {
    fn from(e: bincode::Error) -> Self {
        Self::Encode(e)
    }
}
