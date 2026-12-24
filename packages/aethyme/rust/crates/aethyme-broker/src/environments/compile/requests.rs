//! Host resource requests and variable names of a snapshot.

use super::{
    CAPACITY_KEY, CAPACITY_TTL_SECONDS, CompiledComponent, CompiledEnvironment, NAMESPACE_KEY,
    RESERVATION_TTL_SECONDS,
};
use crate::environments::validate::env_suffix;
use crate::resources::{
    HOST_RESOURCE_REQUEST_SCHEMA_VERSION, HostResourceKind, HostResourceRequest,
    HostResourceRequirement,
};

impl CompiledEnvironment {
    /// Namespace plus one port per listening component. Held from creation
    /// until destroy is confirmed.
    ///
    /// `instance` makes the request id unique per acquisition: the
    /// coordinator never reuses a request id once its lease is released, so
    /// a re-created environment (or a second wake) needs a new one.
    pub fn reservation_request(
        &self,
        holder_pid: Option<u32>,
        instance: u64,
    ) -> HostResourceRequest {
        let mut resources = vec![HostResourceRequirement {
            key: NAMESPACE_KEY.into(),
            resource: HostResourceKind::Namespace {
                prefix: self.env_id.clone(),
            },
        }];
        let keys = self
            .components
            .iter()
            .flat_map(|c| c.port_key.iter().chain(&c.extra_port_keys))
            .chain(&self.reserved_port_keys);
        for key in keys {
            resources.push(HostResourceRequirement {
                key: key.clone(),
                resource: HostResourceKind::TcpPort {
                    start: self.port_range.0,
                    end: self.port_range.1,
                },
            });
        }
        HostResourceRequest {
            schema_version: HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
            request_id: format!("{}:reservation:{instance}", self.env_id),
            repository: self.repository.clone(),
            worktree_fingerprint: self.worktree_fingerprint.clone(),
            run_id: self.env_id.clone(),
            ttl_seconds: RESERVATION_TTL_SECONDS,
            holder_pid,
            resources,
        }
    }

    /// Pool units, held only while the environment runs. `None` for a
    /// zero-unit profile, which never waits for capacity.
    pub fn capacity_request(
        &self,
        holder_pid: Option<u32>,
        instance: u64,
    ) -> Option<HostResourceRequest> {
        let pool = self.pool.as_ref()?;
        Some(HostResourceRequest {
            schema_version: HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
            request_id: format!("{}:capacity:{instance}", self.env_id),
            repository: self.repository.clone(),
            worktree_fingerprint: self.worktree_fingerprint.clone(),
            run_id: self.env_id.clone(),
            ttl_seconds: CAPACITY_TTL_SECONDS,
            holder_pid,
            resources: vec![HostResourceRequirement {
                key: CAPACITY_KEY.into(),
                resource: HostResourceKind::Capacity {
                    pool: pool.lease_pool.clone(),
                    units: self.units,
                    limit: pool.limit,
                    pressure: None,
                },
            }],
        })
    }

    /// Variable names a component's commands receive, with the values known
    /// at compile time. Ports and URLs are filled in once leases are granted.
    pub fn variable_names(&self, component: &CompiledComponent) -> Vec<String> {
        let mut names = vec![
            "AETHYME_ENV_ID".to_string(),
            "AETHYME_ENV_NAMESPACE".into(),
            "AETHYME_ENV_COMPOSE_PROJECT".into(),
            "AETHYME_ENV_PROFILE".into(),
            "AETHYME_ENV_WORKTREE".into(),
            "AETHYME_ENV_HOOK_ATTEMPT".into(),
        ];
        for other in &self.components {
            if other.port_key.is_some() {
                names.push(format!("AETHYME_ENV_PORT_{}", env_suffix(&other.name)));
                names.push(format!("AETHYME_ENV_URL_{}", env_suffix(&other.name)));
            }
            for key in &other.extra_port_keys {
                if let Some(name) = key.strip_prefix("port_") {
                    names.push(format!("AETHYME_ENV_PORT_{}", env_suffix(name)));
                    names.push(format!("AETHYME_ENV_URL_{}", env_suffix(name)));
                }
            }
            names.push(format!("AETHYME_ENV_RECEIPT_{}", env_suffix(&other.name)));
        }
        names.extend(component.env.keys().cloned());
        names.extend(component.pass_env.iter().cloned());
        names.sort();
        names.dedup();
        names
    }
}
