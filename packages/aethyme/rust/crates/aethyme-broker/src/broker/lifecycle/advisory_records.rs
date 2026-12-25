//! Persisting advisories and maintainer recommendations.

use super::*;

impl Broker {
    /// Persist an immutable non-blocking advisory and refresh the generated
    /// outstanding-advisory projection from authoritative database state.
    pub fn persist_advisory(
        &mut self,
        mut advisory: NewAdvisory,
    ) -> Result<Advisory, BrokerOpError> {
        let identity = advisory.identity.trim();
        if identity.is_empty() || identity.len() > 256 {
            return Err(BrokerOpError::InvalidAdvisory {
                reason: "identity must contain 1..=256 bytes".into(),
            });
        }
        advisory.identity = identity.to_string();
        if advisory.paths.len() > 100 || advisory.evidence.len() > 100 {
            return Err(BrokerOpError::InvalidAdvisory {
                reason: "paths and evidence are each limited to 100 entries".into(),
            });
        }
        advisory.paths = advisory
            .paths
            .iter()
            .map(|path| {
                if path.len() > 4_096 {
                    return Err(BrokerOpError::InvalidAdvisory {
                        reason: "each advisory path is limited to 4096 bytes".into(),
                    });
                }
                normalize_lease_path(path)
            })
            .collect::<Result<Vec<_>, _>>()?;
        advisory.paths.sort();
        advisory.paths.dedup();
        for evidence in &advisory.evidence {
            if evidence.kind.trim().is_empty()
                || evidence.kind.len() > 128
                || evidence.summary.trim().is_empty()
                || evidence.summary.len() > 4_096
            {
                return Err(BrokerOpError::InvalidAdvisory {
                    reason: "evidence kind must contain 1..=128 bytes and summary 1..=4096 bytes"
                        .into(),
                });
            }
        }
        if let Some(sha) = &advisory.integration_sha
            && (sha.len() != 40 || !sha.bytes().all(|byte| byte.is_ascii_hexdigit()))
        {
            return Err(BrokerOpError::InvalidAdvisory {
                reason: "integration SHA must be a full 40-character hexadecimal object id".into(),
            });
        }
        if let Some(session_id) = advisory.session_id {
            self.store.session(session_id)?;
        }
        if let Some(queue_entry_id) = advisory.queue_entry_id {
            let queue = self.store.merge_queue()?;
            queue
                .iter()
                .find(|entry| entry.id == queue_entry_id)
                .ok_or_else(|| BrokerOpError::InvalidAdvisory {
                    reason: format!("queue entry {queue_entry_id} does not exist"),
                })?;
        }
        let stored = self.store.record_advisory(&advisory)?;
        self.refresh_advisory_projection()?;
        Ok(stored)
    }

    pub fn advisories(&self, include_all: bool) -> Result<Vec<Advisory>, BrokerOpError> {
        Ok(self.store.advisories(include_all)?)
    }

    /// Derive current maintainer recommendations from a bounded, redacted
    /// history window without mutating advisory or repository state.
    pub fn maintainer_recommendations(
        &self,
    ) -> Result<Vec<crate::MaintainerRecommendation>, BrokerOpError> {
        Ok(crate::recommendations::recommendations_from_store(
            &self.store,
        )?)
    }

    /// Synchronize the explicit maintainer advisory inventory from bounded
    /// history. This is used only by deliberate advisory commands; readiness
    /// and gate doctor keep using the read-only projection above.
    pub fn refresh_maintainer_recommendations(&mut self) -> Result<(), BrokerOpError> {
        let snapshot = crate::recommendations::recommendation_snapshot_from_store(&self.store)?;
        Ok(self.store.sync_maintainer_recommendations(&snapshot)?)
    }
}
