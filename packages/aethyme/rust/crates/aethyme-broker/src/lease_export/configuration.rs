//! The repository and routing configuration of an export.

use super::*;

pub(super) fn resolve_repository_remote(repo: &GitRepo) -> Result<String, LeaseRoutingExportError> {
    let remotes = repo.remotes()?;
    if remotes.iter().any(|remote| remote == "origin") {
        return Ok("origin".into());
    }
    if remotes.len() == 1 {
        return Ok(remotes[0].clone());
    }
    Err(LeaseRoutingExportError::RepositoryIdentity {
        reason: if remotes.is_empty() {
            "no Git remote is configured".into()
        } else {
            "multiple remotes are configured and none is named origin".into()
        },
    })
}

pub(super) fn load_routing_configuration(
    repo: &GitRepo,
    source_commit: &str,
) -> Result<RoutingConfiguration, LeaseRoutingExportError> {
    let Some(text) = repo.config_toml_at_commit(source_commit, "config")? else {
        return Ok(RoutingConfiguration::default());
    };
    let value = text.parse::<toml::Value>().map_err(|error| {
        LeaseRoutingExportError::InvalidRoutingConfiguration {
            reason: error.to_string(),
        }
    })?;
    let Some(routing) = value.get("leases").and_then(|leases| leases.get("routing")) else {
        return Ok(RoutingConfiguration::default());
    };
    let table =
        routing
            .as_table()
            .ok_or_else(|| LeaseRoutingExportError::InvalidRoutingConfiguration {
                reason: "leases.routing must be a table of category = [paths] entries".into(),
            })?;
    let mut categories = BTreeMap::new();
    for (category, paths) in table {
        validate_category(category)?;
        let entries = paths.as_array().ok_or_else(|| {
            LeaseRoutingExportError::InvalidRoutingConfiguration {
                reason: format!("category {category:?} must be an array of paths"),
            }
        })?;
        let mut normalized = BTreeSet::new();
        for entry in entries {
            let path = entry.as_str().ok_or_else(|| {
                LeaseRoutingExportError::InvalidRoutingConfiguration {
                    reason: format!("category {category:?} contains a non-string path"),
                }
            })?;
            let path = crate::broker::normalize_lease_path(path).map_err(|error| {
                LeaseRoutingExportError::InvalidRoutingConfiguration {
                    reason: error.to_string(),
                }
            })?;
            normalized.insert(path);
        }
        categories.insert(category.clone(), normalized.into_iter().collect());
    }
    Ok(RoutingConfiguration { categories })
}

fn validate_category(category: &str) -> Result<(), LeaseRoutingExportError> {
    if category.is_empty()
        || category.len() > 64
        || !category
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(LeaseRoutingExportError::InvalidRoutingConfiguration {
            reason: format!(
                "category {category:?} must contain 1..=64 ASCII letters, digits, '.', '_' or '-'"
            ),
        });
    }
    Ok(())
}
