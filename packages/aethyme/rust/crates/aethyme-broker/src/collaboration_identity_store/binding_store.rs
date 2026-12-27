//! Validating the binding store.

use super::*;

pub(super) fn require_schema(store: &CollaborationStore) -> Result<(), IdentityStoreError> {
    if store.schema_version() < REQUIRED_SCHEMA {
        return Err(IdentityStoreError::UnsupportedSchema {
            actual: store.schema_version(),
        });
    }
    Ok(())
}

pub(super) fn validate_binding_store(
    store: &CollaborationStore,
    binding: &ApprovedProjectBinding,
) -> Result<(), IdentityStoreError> {
    if binding.belongs_to(store) {
        Ok(())
    } else {
        Err(IdentityStoreError::ForeignStore)
    }
}

pub(super) fn validate_committed_binding_files(
    store: &CollaborationStore,
    snapshot: &SourceSnapshot,
    expected_descriptor_bytes: &[u8],
    expected_descriptor_id: &RecordId,
) -> Result<(), IdentityStoreError> {
    const MAX_CONFIG_BYTES: usize = 1024 * 1024;
    let config_bytes =
        source_file_bytes(store, snapshot, b".aethyme/config.toml", MAX_CONFIG_BYTES)?;
    let config_text = std::str::from_utf8(&config_bytes).map_err(|_| {
        IdentityStoreError::Corrupt("committed collaboration config is not UTF-8".into())
    })?;
    let parsed: toml::Value = config_text.parse().map_err(|error| {
        IdentityStoreError::Corrupt(format!(
            "committed collaboration config is invalid: {error}"
        ))
    })?;
    let table = parsed
        .get("collaboration")
        .and_then(toml::Value::as_table)
        .ok_or_else(|| {
            IdentityStoreError::Corrupt(
                "bootstrap snapshot has no committed [collaboration] table".into(),
            )
        })?;
    if table
        .keys()
        .any(|key| !["capture", "project", "descriptor"].contains(&key.as_str()))
    {
        return Err(IdentityStoreError::Corrupt(
            "bootstrap config contains an unsupported collaboration setting".into(),
        ));
    }
    if !matches!(
        table.get("capture").and_then(toml::Value::as_str),
        Some("advisory" | "required")
    ) {
        return Err(IdentityStoreError::Corrupt(
            "bootstrap config does not enable advisory or required capture".into(),
        ));
    }
    let project_text = table
        .get("project")
        .and_then(toml::Value::as_str)
        .ok_or_else(|| {
            IdentityStoreError::Corrupt("bootstrap config has no local project key".into())
        })?;
    let project = ProjectKey::parse(project_text)
        .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
    if project != *store.project() {
        return Err(IdentityStoreError::Corrupt(
            "bootstrap config project key differs from its local state store".into(),
        ));
    }
    if table.get("descriptor").and_then(toml::Value::as_str) != Some(PROJECT_DESCRIPTOR_PATH) {
        return Err(IdentityStoreError::Corrupt(
            "bootstrap config does not name the exact experimental descriptor path".into(),
        ));
    }
    let descriptor_bytes = source_file_bytes(
        store,
        snapshot,
        PROJECT_DESCRIPTOR_PATH.as_bytes(),
        MAX_DESCRIPTOR_BYTES,
    )?;
    if descriptor_bytes != expected_descriptor_bytes {
        return Err(IdentityStoreError::Corrupt(
            "committed bootstrap descriptor differs from the approved archived descriptor".into(),
        ));
    }
    let (_, observed_id) = ProjectDescriptor::from_record(&descriptor_bytes)?;
    if observed_id != *expected_descriptor_id {
        return Err(IdentityStoreError::Corrupt(
            "committed bootstrap descriptor differs from its confirmed RecordId".into(),
        ));
    }
    Ok(())
}
