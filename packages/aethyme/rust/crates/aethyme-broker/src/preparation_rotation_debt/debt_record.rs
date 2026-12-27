//! Building and validating a debt.

use super::*;

impl RotationDebt {
    pub(crate) fn new(
        repository: &str,
        transaction: &str,
        cache_root: DirectoryIdentity,
        original_store: DirectoryIdentity,
    ) -> io::Result<Self> {
        let debt = Self {
            schema: SCHEMA.to_owned(),
            version: VERSION,
            repository: repository.to_owned(),
            transaction: transaction.to_owned(),
            retired_component: format!("{repository}.retired"),
            cache_root,
            original_store,
        };
        debt.validate()?;
        Ok(debt)
    }

    pub(crate) fn retired_component(&self) -> &str {
        &self.retired_component
    }

    pub(super) fn validate(&self) -> io::Result<()> {
        self.cache_root.validate()?;
        self.original_store.validate()?;
        if self.schema != SCHEMA
            || self.version != VERSION
            || !is_hex(&self.repository, 64, 64)
            || !is_hex(&self.transaction, 32, 32)
            || self.retired_component != format!("{}.retired", self.repository)
            || !self.original_store.same_filesystem(&self.cache_root)
        {
            return Err(invalid_record("rotation debt identity is inconsistent"));
        }
        Ok(())
    }

    pub(crate) fn from_journal_payload(
        cache_root: &Path,
        repository: &str,
        bytes: &[u8],
    ) -> io::Result<Self> {
        let debt: Self = serde_json::from_slice(bytes).map_err(|error| {
            invalid_record(&format!("journal rotation debt is malformed: {error}"))
        })?;
        debt.validate()?;
        let root = open_cache_root(cache_root)?;
        let identity = identity_for_directory(&root)?;
        if let Some(error) =
            unproven_renumbered_record(&debt.cache_root, &identity, "journal rotation debt")
        {
            return Err(error);
        }
        if debt.repository != repository
            || !debt.cache_root.same_directory(&identity)
            || encode(&debt)? != bytes
        {
            return Err(invalid_record(
                "journal rotation debt does not match its repository or cache root",
            ));
        }
        Ok(debt)
    }
}
