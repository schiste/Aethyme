//! Encoding and decoding the version 2 storage context handed to a child.

use super::*;

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CapturedBrokerStorageContextV2 {
    version: u32,
    repository_root: PathBuf,
    git_common_dir: PathBuf,
    #[serde(deserialize_with = "deserialize_required_option")]
    host_state_dir: Option<PathBuf>,
    #[serde(deserialize_with = "deserialize_required_option")]
    host_resource_db_path: Option<PathBuf>,
    #[serde(deserialize_with = "deserialize_required_option")]
    host_cache_dir: Option<PathBuf>,
    #[serde(deserialize_with = "deserialize_required_option")]
    host_operation_db_path: Option<PathBuf>,
    #[serde(deserialize_with = "deserialize_required_option")]
    worktree_root_override: Option<PathBuf>,
    #[serde(deserialize_with = "deserialize_required_option")]
    worktree_root_environment_override: Option<PathBuf>,
    #[serde(deserialize_with = "deserialize_required_option")]
    collaboration_state_dir: Option<PathBuf>,
    host_state_dir_is_explicit: bool,
}

impl CapturedBrokerStorageContextV2 {
    pub(super) fn from_context(context: &BrokerStorageContext) -> Result<Self, String> {
        context.ensure_absolute_paths()?;
        if context.preparation_cache_root_override.is_some()
            || context.preparation_cache_root_identity.is_some()
            || context.preparation_cache_root_state.is_some()
            || context.preparation_cache_root_handle.is_some()
        {
            return Err("the legacy V2 context cannot encode a preparation-cache override".into());
        }
        let repository_root = context
            .repository_root
            .clone()
            .ok_or_else(|| "child context has no repository root binding".to_string())?;
        let git_common_dir = context
            .git_common_dir
            .clone()
            .ok_or_else(|| "child context has no Git common-directory binding".to_string())?;
        Ok(Self {
            version: BROKER_OPEN_STORAGE_CONTEXT_LEGACY_VERSION,
            repository_root,
            git_common_dir,
            host_state_dir: context.host_state_dir.clone(),
            host_resource_db_path: context.host_resource_db_path.clone(),
            host_cache_dir: context.host_cache_dir.clone(),
            host_operation_db_path: context.host_operation_db_path.clone(),
            worktree_root_override: context.worktree_root_override.clone(),
            worktree_root_environment_override: context.worktree_root_environment_override.clone(),
            collaboration_state_dir: context.collaboration_state_dir.clone(),
            host_state_dir_is_explicit: context.host_state_dir_is_explicit,
        })
    }

    pub(super) fn into_context(self) -> Result<BrokerStorageContext, String> {
        if self.version != BROKER_OPEN_STORAGE_CONTEXT_LEGACY_VERSION {
            return Err(format!(
                "unsupported child-context version {}; expected {}",
                self.version, BROKER_OPEN_STORAGE_CONTEXT_LEGACY_VERSION
            ));
        }
        let context = BrokerStorageContext {
            repository_root: Some(self.repository_root),
            git_common_dir: Some(self.git_common_dir),
            host_state_dir: self.host_state_dir,
            host_resource_db_path: self.host_resource_db_path,
            host_cache_dir: self.host_cache_dir,
            host_operation_db_path: self.host_operation_db_path,
            worktree_root_override: self.worktree_root_override,
            worktree_root_environment_override: self.worktree_root_environment_override,
            collaboration_state_dir: self.collaboration_state_dir,
            preparation_cache_root_override: None,
            preparation_cache_root_identity: None,
            preparation_cache_root_state: None,
            preparation_cache_root_handle: None,
            host_state_dir_is_explicit: self.host_state_dir_is_explicit,
            capture_error: None,
        };
        context.ensure_absolute_paths()?;
        if context.worktree_root_override.is_some()
            && context.worktree_root_environment_override.is_some()
        {
            return Err("child context contains both exact and environment worktree roots".into());
        }
        let expected_resource_db = context
            .host_state_dir
            .as_deref()
            .map(|directory| directory.join("host-resources.db"));
        if context.host_resource_db_path != expected_resource_db {
            return Err(
                "child context host resource database does not match its state root".into(),
            );
        }
        Ok(context)
    }

    pub(super) fn encode(context: &BrokerStorageContext) -> Result<String, BrokerOpError> {
        let payload =
            Self::from_context(context).map_err(|reason| BrokerOpError::InvalidStorageContext {
                reason: reason.into_boxed_str(),
            })?;
        let encoded = serde_json::to_string(&payload).map_err(|error| {
            BrokerOpError::InvalidStorageContext {
                reason: format!("cannot encode child context: {error}").into_boxed_str(),
            }
        })?;
        if encoded.len() > BROKER_OPEN_STORAGE_CONTEXT_MAX_BYTES {
            return Err(BrokerOpError::InvalidStorageContext {
                reason: "child context exceeds its size bound".into(),
            });
        }
        Ok(encoded)
    }
}
