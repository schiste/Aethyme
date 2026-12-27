//! Committing and rotating a session.

use super::*;

impl<'db> IndexSession<'db> {
    /// Append `node_id` under lowercased `name` in SYMBOL_BY_NAME.
    /// No counter increment — folded into a parent symbol insert.
    pub fn add_symbol_index(
        &mut self,
        name_lower: &str,
        node_id: &str,
    ) -> Result<(), GraphStoreError> {
        let txn = self
            .txn
            .as_ref()
            .expect("IndexSession invariant: txn present");
        let mut t = txn.open_multimap_table(SYMBOL_BY_NAME)?;
        t.insert(name_lower, node_id)?;
        Ok(())
    }

    /// Append `node_id` under a lowercased symbol component in
    /// SYMBOL_BY_COMPONENT. No counter increment — folded into a parent symbol
    /// insert.
    pub fn add_symbol_component_index(
        &mut self,
        component_lower: &str,
        node_id: &str,
    ) -> Result<(), GraphStoreError> {
        let txn = self
            .txn
            .as_ref()
            .expect("IndexSession invariant: txn present");
        let mut t = txn.open_multimap_table(SYMBOL_BY_COMPONENT)?;
        t.insert(component_lower, node_id)?;
        Ok(())
    }

    /// Append `node_id` under a lowercased file-path component in
    /// SYMBOL_BY_PATH_COMPONENT. No counter increment — folded into a parent
    /// symbol insert.
    pub fn add_symbol_path_component_index(
        &mut self,
        component_lower: &str,
        node_id: &str,
    ) -> Result<(), GraphStoreError> {
        let txn = self
            .txn
            .as_ref()
            .expect("IndexSession invariant: txn present");
        let mut t = txn.open_multimap_table(SYMBOL_BY_PATH_COMPONENT)?;
        t.insert(component_lower, node_id)?;
        Ok(())
    }
}
