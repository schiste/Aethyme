//! Locking and the driver context.

use super::{EXCLUSIVE_KEY_TTL_SECONDS, Lifecycle, LifecycleError, now_ms};
use crate::environments::compile::CompiledEnvironment;
use crate::environments::drivers::DriverContext;
use crate::environments::exec::Bindings;
use crate::resources::{
    HOST_RESOURCE_REQUEST_SCHEMA_VERSION, HostResourceKind, HostResourceRequest,
    HostResourceRequirement,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::time::Duration;

impl Lifecycle {
    /// Run `body` holding the exclusive host key `name`, released afterwards
    /// whatever `body` returns. `None` when another holder kept the key past
    /// `wait` (or the key could not be acquired), and `body` did not run.
    pub(in crate::environments) fn exclusive<T>(
        &mut self,
        repository: &str,
        name: &str,
        wait: Duration,
        body: impl FnOnce(&mut Self) -> T,
    ) -> Option<T> {
        // Request ids are unique forever, and a repeated id is a replay of
        // the same request: two threads asking in one millisecond must not
        // share one, or both would be granted the key.
        static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let digest = format!("{:x}", Sha256::digest(name.as_bytes()));
        let request = HostResourceRequest {
            schema_version: HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
            request_id: format!(
                "env-key:{}:{}:{}:{sequence}",
                &digest[..24],
                std::process::id(),
                now_ms()
            ),
            repository: repository.to_string(),
            worktree_fingerprint: "environment-key".into(),
            run_id: format!("env-key-{}", &digest[..12]),
            ttl_seconds: EXCLUSIVE_KEY_TTL_SECONDS,
            holder_pid: Some(std::process::id()),
            resources: vec![HostResourceRequirement {
                key: "key".into(),
                resource: HostResourceKind::ExclusiveKey {
                    name: name.to_string(),
                },
            }],
        };
        let grant = self
            .coordinator
            .acquire_with_wait(&request, wait, |_| {})
            .ok()?;
        let result = body(self);
        crate::warn_unrecorded(
            "release an environment key",
            self.coordinator.release(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
            ),
        );
        Some(result)
    }

    pub(in crate::environments) fn operation_lock(
        &self,
        env_id: &str,
    ) -> Result<crate::file_lock::ExclusiveFileLock, LifecycleError> {
        crate::file_lock::try_acquire_environment_operation_lock(&self.root, env_id)
            .map_err(|error| LifecycleError::Io(error.to_string()))
    }

    pub(in crate::environments) fn context<'a>(
        &self,
        environment: &'a CompiledEnvironment,
        component: &'a super::super::compile::CompiledComponent,
        bindings: &'a Bindings,
        attempt: u32,
    ) -> DriverContext<'a> {
        DriverContext {
            environment,
            component,
            bindings,
            attempt,
            directory: self.root.join(&environment.env_id),
            hook_timeout: self.hook_timeout,
        }
    }

    pub(in crate::environments) fn receipts(
        &self,
        env_id: &str,
    ) -> Result<BTreeMap<String, Value>, LifecycleError> {
        Ok(self
            .store
            .components(env_id)?
            .into_iter()
            .filter_map(|c| c.receipt.map(|r| (c.component, r)))
            .collect())
    }
}
