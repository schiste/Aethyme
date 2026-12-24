//! Applying the durability of an index write.

use super::*;

impl IndexDurability {
    pub(super) fn apply(self, txn: &mut WriteTransaction) -> Result<(), GraphStoreError> {
        let durability = match self {
            Self::Immediate => redb::Durability::Immediate,
            Self::None => redb::Durability::None,
        };
        txn.set_durability(durability)?;
        Ok(())
    }
}
