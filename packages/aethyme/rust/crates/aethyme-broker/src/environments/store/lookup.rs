//! Finding environment records.

use super::{EnvironmentRecord, EnvironmentStore, StoreError, load_record, valid_env_id};
use rusqlite::params;

impl EnvironmentStore {
    pub fn get(&self, env_id: &str) -> Result<Option<EnvironmentRecord>, StoreError> {
        load_record(&self.conn, env_id)
    }

    /// Resolve a full id or a prefix of at least 8 characters.
    pub fn resolve(&self, id_or_prefix: &str) -> Result<EnvironmentRecord, StoreError> {
        if valid_env_id(id_or_prefix) {
            return self
                .get(id_or_prefix)?
                .ok_or_else(|| StoreError::NotFound(id_or_prefix.into()));
        }
        if id_or_prefix.len() < 8
            || !id_or_prefix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(StoreError::NotFound(id_or_prefix.into()));
        }
        let mut statement = self
            .conn
            .prepare("SELECT env_id FROM environments WHERE env_id LIKE ?1 || '%' LIMIT 2")?;
        let ids: Vec<String> = statement
            .query_map(params![id_or_prefix], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        match ids.as_slice() {
            [one] => self
                .get(one)?
                .ok_or_else(|| StoreError::NotFound(one.clone())),
            [] => Err(StoreError::NotFound(id_or_prefix.into())),
            _ => Err(StoreError::Ambiguous(id_or_prefix.into())),
        }
    }

    /// Environments, newest first. `repository` narrows to one repository.
    pub fn list(&self, repository: Option<&str>) -> Result<Vec<EnvironmentRecord>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT env_id FROM environments WHERE ?1 IS NULL OR repository = ?1
             ORDER BY updated_at DESC, env_id",
        )?;
        let ids: Vec<String> = statement
            .query_map(params![repository], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        ids.iter()
            .filter_map(|id| load_record(&self.conn, id).transpose())
            .collect()
    }

    /// Whether any recorded environment needs a running supervisor.
    pub fn any_needs_supervisor(&self) -> Result<bool, StoreError> {
        Ok(self
            .list(None)?
            .iter()
            .any(|record| record.phase.needs_supervisor()))
    }
}
