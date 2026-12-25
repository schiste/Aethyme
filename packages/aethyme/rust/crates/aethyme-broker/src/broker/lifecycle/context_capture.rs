//! Capturing the storage context a broker was opened with.

use super::*;

impl BrokerStorageContext {
    /// Stable identifier for maintenance state owned by this exact captured
    /// storage context. The legacy context remains byte-for-byte stable when
    /// the separate preparation-cache root is unset.
    pub(crate) fn artifact_sweep_namespace(&self) -> Result<String, BrokerOpError> {
        self.ensure_valid()?;
        if self.preparation_cache_root_override.is_some() {
            let encoded = CapturedBrokerStorageContextV4::encode(self)?;
            let mut digest = Sha256::new();
            digest.update(ARTIFACT_SWEEP_NAMESPACE_V4_DOMAIN);
            digest.update(encoded.as_bytes());
            return Ok(format!("{:x}", digest.finalize()));
        }
        let encoded = CapturedBrokerStorageContextV2::encode(self)?;
        let mut digest = Sha256::new();
        digest.update(ARTIFACT_SWEEP_NAMESPACE_V2_DOMAIN);
        digest.update(encoded.as_bytes());
        Ok(format!("{:x}", digest.finalize()))
    }

    pub(super) fn capture(options: BrokerOpenOptions) -> Self {
        if let Some(encoded) = std::env::var_os(BROKER_OPEN_STORAGE_CONTEXT_ENV) {
            if options.host_state_dir.is_some()
                || options.host_cache_dir.is_some()
                || options.host_operation_db_path.is_some()
                || options.worktree_root.is_some()
                || options.collaboration_state_dir.is_some()
                || options.preparation_cache_root.is_some()
            {
                return Self::invalid(
                    "an explicit BrokerOpenOptions value cannot be combined with a child context",
                );
            }
            let Some(encoded) = encoded.to_str() else {
                return Self::invalid("child context is not valid UTF-8");
            };
            if encoded.len() > BROKER_OPEN_STORAGE_CONTEXT_MAX_BYTES {
                return Self::invalid("child context exceeds its size bound");
            }
            let payload = match serde_json::from_str::<serde_json::Value>(encoded) {
                Ok(payload) => payload,
                Err(error) => {
                    return Self::invalid(format!("child context is malformed: {error}"));
                }
            };
            let version = match payload.get("version").and_then(serde_json::Value::as_u64) {
                Some(version) => version,
                None => return Self::invalid("child context has no supported version"),
            };
            return match version {
                value if value == u64::from(BROKER_OPEN_STORAGE_CONTEXT_LEGACY_VERSION) => {
                    match serde_json::from_str::<CapturedBrokerStorageContextV2>(encoded) {
                        Ok(decoded) => decoded.into_context().unwrap_or_else(Self::invalid),
                        Err(error) => Self::invalid(format!("child context is malformed: {error}")),
                    }
                }
                value if value == u64::from(BROKER_OPEN_STORAGE_CONTEXT_V4_VERSION) => {
                    match serde_json::from_str::<CapturedBrokerStorageContextV4>(encoded) {
                        Ok(decoded) => decoded.into_context().unwrap_or_else(Self::invalid),
                        Err(error) => Self::invalid(format!("child context is malformed: {error}")),
                    }
                }
                _ => Self::invalid(format!("unsupported child-context version {version}")),
            };
        }

        let explicit_host_state_dir = options.host_state_dir.is_some();
        let inherited_explicit_host_state =
            match std::env::var_os(BROKER_OPEN_HOST_STATE_EXPLICIT_ENV)
                .and_then(|value| value.into_string().ok())
                .as_deref()
            {
                Some("true") => true,
                Some("false") => false,
                _ => crate::host_state::host_state_dir_is_explicit(),
            };
        let preparation_cache_root_override = options
            .preparation_cache_root
            .or_else(|| environment_path(PREPARATION_CACHE_ROOT_ENV));
        let (
            preparation_cache_root_override,
            preparation_cache_root_identity,
            preparation_cache_root_state,
            preparation_cache_root_handle,
        ) = match preparation_cache_root_override {
            Some(path) => match capture_preparation_cache_root(&path) {
                Ok((canonical, identity, state, directory)) => (
                    Some(canonical),
                    Some(identity),
                    Some(state),
                    Some(directory),
                ),
                Err(reason) => return Self::invalid(reason),
            },
            None => (None, None, None, None),
        };
        let host_state_dir = options
            .host_state_dir
            .or_else(crate::host_state::default_host_state_dir);
        let host_resource_db_path = host_state_dir
            .as_ref()
            .map(|directory| directory.join("host-resources.db"));
        let host_operation_db_path = options
            .host_operation_db_path
            .or_else(|| environment_path(BROKER_OPEN_HOST_OPERATION_DB_ENV))
            .or_else(|| {
                host_state_dir
                    .as_ref()
                    .map(|directory| directory.join("host-operations.db"))
            });
        let worktree_root_override = options
            .worktree_root
            .or_else(|| environment_path(BROKER_OPEN_WORKTREE_ROOT_ENV));
        let worktree_root_environment_override = if worktree_root_override.is_none() {
            environment_path("AETHYME_WORKTREE_ROOT")
        } else {
            None
        };
        let collaboration_state_dir = options
            .collaboration_state_dir
            .or_else(|| environment_path(BROKER_OPEN_COLLABORATION_ROOT_ENV));
        let host_cache_dir = options
            .host_cache_dir
            .or_else(crate::host_state::default_host_cache_dir);

        let mut context = Self {
            host_state_dir_is_explicit: explicit_host_state_dir || inherited_explicit_host_state,
            host_state_dir,
            host_resource_db_path,
            host_cache_dir,
            host_operation_db_path,
            worktree_root_override,
            worktree_root_environment_override,
            collaboration_state_dir,
            preparation_cache_root_override,
            preparation_cache_root_identity,
            preparation_cache_root_state,
            preparation_cache_root_handle,
            capture_error: None,
            ..Self::default()
        };
        if let Err(reason) = context.anchor_relative_paths() {
            return Self::invalid(reason);
        }
        if let Err(error) = context.validate_preparation_cache_root_override() {
            return Self::invalid(error.to_string());
        }
        context
    }

    pub(crate) fn capture_for_repository(repo: &GitRepo) -> Result<Self, BrokerOpError> {
        let mut context = Self::capture(BrokerOpenOptions::default());
        context.ensure_valid()?;
        context.bind_repository(repo)?;
        Ok(context)
    }
}
