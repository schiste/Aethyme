//! Compiling a profile into an environment snapshot.

use super::{
    COMPILED_SCHEMA, CompileContext, CompileError, CompiledEnvironment, CompiledPool,
    SnapshotSource, compile_component, environment_id, topological_order,
};
use crate::environments::spec::{EnvironmentsFile, HostEnvironmentsFile, PoolScope};
use crate::environments::validate::{effective_rank, pool_limit, profile_pool};
use sha2::{Digest, Sha256};

pub fn compile(
    file: &EnvironmentsFile,
    host: &HostEnvironmentsFile,
    profile_name: &str,
    file_label: &str,
    context: &CompileContext,
) -> Result<CompiledEnvironment, CompileError> {
    let (index, profile) = file
        .profiles
        .iter()
        .enumerate()
        .find(|(_, p)| p.name == profile_name)
        .ok_or_else(|| CompileError::UnknownProfile(profile_name.to_string()))?;
    let order = topological_order(&profile.components).ok_or(CompileError::Invalid)?;
    let pool = if profile.units > 0 {
        let name = profile_pool(file, profile).ok_or(CompileError::Invalid)?;
        let spec = file.pools.get(name).ok_or(CompileError::Invalid)?;
        let limit = pool_limit(file, host, name).ok_or(CompileError::Invalid)?;
        let lease_pool = match spec.scope {
            PoolScope::Repository => format!("env:{}:{name}", context.repository),
            PoolScope::Host => format!("env:host:{name}"),
        };
        Some(CompiledPool {
            name: name.to_string(),
            lease_pool,
            scope: spec.scope,
            limit,
            preempt: spec.preempt,
            min_active_seconds: spec.min_active_seconds,
        })
    } else {
        None
    };
    let components = order
        .into_iter()
        .map(|component| compile_component(file, component))
        .collect();
    let env_id = environment_id(&context.repository, &context.owner, &profile.name);
    let mut compiled = CompiledEnvironment {
        schema: COMPILED_SCHEMA.into(),
        env_id,
        repository: context.repository.clone(),
        owner: context.owner.clone(),
        worktree_fingerprint: context.worktree_fingerprint.clone(),
        profile: profile.name.clone(),
        rank: effective_rank(index, profile),
        priority: profile.priority,
        units: profile.units,
        pool,
        idle_seconds: profile.idle_seconds.unwrap_or(file.default_idle_seconds),
        route_domain: file.route_domain.clone(),
        port_range: (file.ports.start, file.ports.end),
        uses_shared: profile.uses_shared.clone(),
        components,
        reserved_port_keys: Vec::new(),
        max_pin_seconds: file.max_pin_seconds,
        max_exec_busy_seconds: file.max_exec_busy_seconds,
        source: SnapshotSource {
            file: file_label.to_string(),
            file_digest: context.source_digest.clone(),
            commit: context.source_commit.clone(),
            dirty: context.source_dirty,
        },
        digest: String::new(),
    };
    compiled.digest = snapshot_digest(&compiled);
    Ok(compiled)
}

pub(super) fn snapshot_digest(compiled: &CompiledEnvironment) -> String {
    let mut normalized = compiled.clone();
    normalized.digest = String::new();
    // Keep-awake caps change no component: `env up` refreshes them in place
    // instead of asking for a reconfigure.
    normalized.max_pin_seconds = None;
    normalized.max_exec_busy_seconds = None;
    normalized.source = SnapshotSource {
        file: String::new(),
        file_digest: String::new(),
        commit: None,
        dirty: false,
    };
    let bytes = serde_json::to_vec(&normalized).unwrap_or_default();
    format!("{:x}", Sha256::digest(bytes))
}
