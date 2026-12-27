//! Reading and writing namespaced meta values.

use super::*;

impl Broker {
    pub(in super::super) fn artifact_sweep_meta_get(
        &mut self,
        legacy_key: &str,
    ) -> Result<Option<String>, BrokerOpError> {
        self.ensure_artifact_sweep_namespace()?;
        let key = self.artifact_sweep_key(legacy_key)?;
        let _span = crate::phase_telemetry::span("artifact_sweep_meta_read");
        Ok(self.store().meta_get(&key)?)
    }

    pub(in super::super) fn artifact_sweep_meta_set(
        &mut self,
        legacy_key: &str,
        value: &str,
    ) -> Result<(), BrokerOpError> {
        self.ensure_artifact_sweep_namespace()?;
        let key = self.artifact_sweep_key(legacy_key)?;
        self.store().meta_set(&key, value)?;
        Ok(())
    }
}
