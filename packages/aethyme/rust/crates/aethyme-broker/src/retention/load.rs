//! Loading the policy from the repository.

use super::*;

pub(super) fn unknown_retention_field_warning(
    field: String,
    schema_version: u32,
) -> RetentionConfigWarning {
    RetentionConfigWarning {
        message: format!(
            "unknown field `{field}` for retention schema {schema_version}; ignored so known retention settings remain active; check its spelling or upgrade Aethyme if intentional"
        ),
        field,
    }
}

pub(super) fn unknown_broker_field_warning(field: String) -> RetentionConfigWarning {
    RetentionConfigWarning {
        message: format!(
            "unknown broker configuration field `{field}`; ignored so known broker settings remain active; check its spelling or upgrade Aethyme if intentional"
        ),
        field,
    }
}

/// Read the version marker before deserializing the policy's field set.
///
/// The version is the compatibility boundary: an older binary can safely
/// ignore a field it does not know while still applying the fields it does
/// know, but it must refuse a schema whose semantics it cannot interpret.
pub fn load_retention_policy_report(
    repo: &Path,
) -> Result<RetentionPolicyLoadReport, RetentionConfigError> {
    // `.aethyme/broker.toml`, `.yaml` or `.yml` (#1223), as TOML text.
    let text =
        match aethyme_config::read_config_toml(&repo.join(aethyme_config::CONFIG_DIR), "broker") {
            Ok(Some((_, text))) => text,
            Ok(None) => {
                return Ok(RetentionPolicyLoadReport {
                    policy: RetentionPolicy::default(),
                    warnings: Vec::new(),
                });
            }
            Err(error) => return Err(RetentionConfigError::Parse(error.to_string())),
        };

    let root: toml::Value = toml::from_str(&text)
        .map_err(|error: toml::de::Error| RetentionConfigError::Parse(error.to_string()))?;
    let root = root.as_table().ok_or_else(|| {
        RetentionConfigError::Parse("the document root must be a TOML table".into())
    })?;
    let mut warnings = Vec::new();
    for field in root.keys().filter(|field| field.as_str() != "retention") {
        warnings.push(unknown_broker_field_warning(format!("broker.{field}")));
    }

    let retention = match root.get("retention") {
        None => toml::map::Map::new(),
        Some(toml::Value::Table(retention)) => retention.clone(),
        Some(_) => {
            return Err(RetentionConfigError::Parse(
                "the `retention` value must be a TOML table".into(),
            ));
        }
    };
    let schema_version = match retention.get("schema_version") {
        None => RETENTION_POLICY_SCHEMA_VERSION,
        Some(toml::Value::Integer(value)) if (0..=i64::from(u32::MAX)).contains(value) => {
            *value as u32
        }
        Some(_) => {
            return Err(RetentionConfigError::Parse(
                "retention.schema_version must be an unsigned integer".into(),
            ));
        }
    };
    if schema_version != RETENTION_POLICY_SCHEMA_VERSION {
        return Err(RetentionConfigError::UnsupportedSchema {
            found: schema_version,
            supported: RETENTION_POLICY_SCHEMA_VERSION,
        });
    }

    let mut known_fields = toml::map::Map::new();
    for (field, value) in retention {
        if RETENTION_POLICY_FIELDS.contains(&field.as_str()) {
            known_fields.insert(field, value);
        } else {
            warnings.push(unknown_retention_field_warning(
                format!("retention.{field}"),
                schema_version,
            ));
        }
    }
    warnings.sort_by(|left, right| left.field.cmp(&right.field));

    let policy: RetentionPolicy = toml::Value::Table(known_fields)
        .try_into()
        .map_err(|error: toml::de::Error| RetentionConfigError::Parse(error.to_string()))?;
    policy.validate()?;
    Ok(RetentionPolicyLoadReport { policy, warnings })
}

pub fn load_retention_policy(repo: &Path) -> Result<RetentionPolicy, RetentionConfigError> {
    Ok(load_retention_policy_report(repo)?.policy)
}
