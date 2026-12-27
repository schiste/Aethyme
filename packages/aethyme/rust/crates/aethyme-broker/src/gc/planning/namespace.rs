//! The per-repository namespace of sweep meta keys.

use super::*;

impl Broker {
    pub(in super::super) fn ensure_artifact_sweep_namespace(
        &mut self,
    ) -> Result<String, BrokerOpError> {
        if let Some(namespace) = self.artifact_sweep_namespace.get() {
            return Ok(namespace.clone());
        }
        let namespace = {
            let _span = crate::phase_telemetry::span("artifact_sweep_namespace_resolve");
            self.storage_context().artifact_sweep_namespace()?
        };
        let registration = self.store().register_artifact_sweep_namespace(&namespace)?;
        match registration {
            crate::broker::ArtifactSweepNamespaceRegistration::Registered => {
                Ok(self
                    .artifact_sweep_namespace
                    .get_or_init(|| namespace.clone())
                    .clone())
            }
            crate::broker::ArtifactSweepNamespaceRegistration::AtCapacity => {
                Err(BrokerOpError::InvalidStorageContext {
                    reason: "artifact-sweep context registry is full (64 namespaces); no sweep state was read or changed".into(),
                })
            }
            crate::broker::ArtifactSweepNamespaceRegistration::InvalidRegistry => {
                Err(BrokerOpError::InvalidStorageContext {
                    reason: "artifact-sweep context registry is invalid or exceeds its 8 KiB bound; its raw value was preserved and maintenance refused".into(),
                })
            }
        }
    }

    pub(in super::super) fn artifact_sweep_namespace(&self) -> Result<&str, BrokerOpError> {
        self.artifact_sweep_namespace
            .get()
            .map(String::as_str)
            .ok_or_else(|| BrokerOpError::InvalidStorageContext {
                reason: "artifact-sweep context namespace was not registered before state access"
                    .into(),
            })
    }

    pub(in super::super) fn artifact_sweep_key(
        &self,
        legacy_key: &str,
    ) -> Result<String, BrokerOpError> {
        Ok(scoped_artifact_sweep_key(
            self.artifact_sweep_namespace()?,
            legacy_key,
        ))
    }
}
