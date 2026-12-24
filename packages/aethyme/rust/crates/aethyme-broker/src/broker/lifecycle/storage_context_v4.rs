//! Encoding and decoding the version 4 storage context handed to a child.

use super::*;

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CapturedBrokerStorageContextV4 {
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
    preparation_cache_root: PathBuf,
    preparation_cache_root_identity: Vec<u8>,
    preparation_cache_nonce: String,
    preparation_cache_namespace_identity: Vec<u8>,
    preparation_cache_coordinator_db_path: PathBuf,
    host_state_dir_is_explicit: bool,
}

pub(super) fn deserialize_required_option<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    <Option<T> as serde::Deserialize>::deserialize(deserializer)
}

impl CapturedBrokerStorageContextV4 {
    pub(super) fn from_context(context: &BrokerStorageContext) -> Result<Self, String> {
        context
            .ensure_absolute_paths()
            .map_err(|error| error.to_string())?;
        context
            .validate_preparation_cache_root_override()
            .map_err(|error| error.to_string())?;
        let repository_root = context
            .repository_root
            .clone()
            .ok_or_else(|| "child context has no repository root binding".to_string())?;
        let git_common_dir = context
            .git_common_dir
            .clone()
            .ok_or_else(|| "child context has no Git common-directory binding".to_string())?;
        let root = context
            .preparation_cache_root_override
            .clone()
            .ok_or_else(|| "V4 child context has no preparation-cache override".to_string())?;
        let root_identity = context
            .preparation_cache_root_identity
            .clone()
            .ok_or_else(|| "V4 child context has no captured root identity".to_string())?;
        let cache_identity = match context.preparation_cache_root_state.as_ref() {
            Some(crate::broker::PreparationCacheRootState::Marked {
                coordinator_db_path,
                nonce,
                cache_root_identity: Some(identity),
            }) => {
                let captured_resource_db =
                    context.host_resource_db_path.as_deref().ok_or_else(|| {
                        "V4 child context has no captured host-resource database".to_string()
                    })?;
                let canonical = canonical_coordinator_db_path(captured_resource_db)?;
                if &canonical != coordinator_db_path {
                    return Err("V4 child context host-resource database differs from the preparation-cache root binding".into());
                }
                (nonce.clone(), identity.clone(), coordinator_db_path.clone())
            }
            _ => {
                return Err(
                    "an uninitialized or incomplete preparation-cache root cannot be sent to a child"
                        .into(),
                );
            }
        };
        if context.preparation_cache_root_handle.is_none() {
            return Err("V4 child context has no retained preparation-cache root handle".into());
        }
        Ok(Self {
            version: BROKER_OPEN_STORAGE_CONTEXT_V4_VERSION,
            repository_root,
            git_common_dir,
            host_state_dir: context.host_state_dir.clone(),
            host_resource_db_path: context.host_resource_db_path.clone(),
            host_cache_dir: context.host_cache_dir.clone(),
            host_operation_db_path: context.host_operation_db_path.clone(),
            worktree_root_override: context.worktree_root_override.clone(),
            worktree_root_environment_override: context.worktree_root_environment_override.clone(),
            collaboration_state_dir: context.collaboration_state_dir.clone(),
            preparation_cache_root: root,
            preparation_cache_root_identity: root_identity,
            preparation_cache_nonce: cache_identity.0,
            preparation_cache_namespace_identity: cache_identity.1,
            preparation_cache_coordinator_db_path: cache_identity.2,
            host_state_dir_is_explicit: context.host_state_dir_is_explicit,
        })
    }

    pub(super) fn into_context(self) -> Result<BrokerStorageContext, String> {
        if self.version != BROKER_OPEN_STORAGE_CONTEXT_V4_VERSION {
            return Err(format!(
                "unsupported child-context version {}; expected {}",
                self.version, BROKER_OPEN_STORAGE_CONTEXT_V4_VERSION
            ));
        }
        let (canonical, root_identity, state, directory) =
            capture_preparation_cache_root(&self.preparation_cache_root)?;
        if canonical != self.preparation_cache_root
            || root_identity != self.preparation_cache_root_identity
        {
            return Err("V4 child context preparation-cache root identity changed".into());
        }
        match &state {
            crate::broker::PreparationCacheRootState::Marked {
                coordinator_db_path,
                nonce,
                cache_root_identity: Some(identity),
            } if nonce == &self.preparation_cache_nonce
                && identity == &self.preparation_cache_namespace_identity
                && coordinator_db_path == &self.preparation_cache_coordinator_db_path => {}
            _ => {
                return Err(
                    "V4 child context marker or nonce namespace is missing or changed".into(),
                );
            }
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
            preparation_cache_root_override: Some(canonical),
            preparation_cache_root_identity: Some(root_identity),
            preparation_cache_root_state: Some(state),
            preparation_cache_root_handle: Some(directory),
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
        let captured_resource_db = context
            .host_resource_db_path
            .as_deref()
            .ok_or_else(|| "V4 child context has no captured host-resource database".to_string())?;
        if canonical_coordinator_db_path(captured_resource_db)?
            != self.preparation_cache_coordinator_db_path
        {
            return Err(
                "V4 child context host-resource database binding does not match its captured path"
                    .into(),
            );
        }
        context
            .validate_preparation_cache_root_override()
            .map_err(|error| error.to_string())?;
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
