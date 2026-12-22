use super::*;

pub(super) fn key(session: i64) -> String {
    format!("knowledge.initiative.v1.{session}")
}

impl Broker {
    pub fn register_initiative(&self, item: &Initiative) -> io::Result<()> {
        let _span = crate::phase_telemetry::span("initiative_register");
        if !enabled()
            || item.status != Status::Active
            || item.revision != 1
            || item.objective.trim().is_empty()
            || item.scope.is_empty()
            || item.scope.iter().any(|id| id.trim().is_empty())
            || item.closure.is_some()
            || !item.artifacts.is_empty()
            || self
                .store_ref()
                .session(item.owner_session)
                .map_err(io::Error::other)?
                .status
                .is_closed()
        {
            return Err(io::Error::other("registration disabled or invalid"));
        }
        self.persist_initiative(None, item)
    }

    pub(super) fn persist_initiative(
        &self,
        old: Option<&Initiative>,
        item: &Initiative,
    ) -> io::Result<()> {
        let expected = old.map(serde_json::to_string).transpose()?;
        let bytes = serde_json::to_string(item)?;
        if bytes.len() > 1024 * 1024
            || !self
                .store_ref()
                .meta_compare_and_set(&key(item.owner_session), expected.as_deref(), &bytes)
                .map_err(io::Error::other)?
        {
            return Err(io::Error::other("initiative too large or stale revision"));
        }
        Ok(())
    }

    pub fn initiative(
        &self,
        session: i64,
        clearance: Visibility,
    ) -> io::Result<Option<Initiative>> {
        if !enabled() {
            return Ok(None);
        }
        let Some(text) = self
            .store_ref()
            .meta_get(&key(session))
            .map_err(io::Error::other)?
        else {
            return Ok(None);
        };
        let item: Initiative = serde_json::from_str(&text)?;
        if item.owner_session != session
            || item.visibility > clearance
            || item.artifacts.iter().any(|a| a.visibility > clearance)
        {
            return Err(io::Error::other("initiative unavailable"));
        }
        Ok(Some(item))
    }
}
