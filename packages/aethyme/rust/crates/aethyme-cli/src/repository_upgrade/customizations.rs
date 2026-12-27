//! Which managed files were customized.

use super::*;

pub(super) fn classify_gates(repo: &Path) -> Result<RepositoryCustomizationClassification, String> {
    if yaml_gates_path(repo).is_some() {
        // YAML gates are repository-owned and never rewritten; any needed
        // edit is a `manual_yaml_edit_required` blocker instead.
        return Ok(RepositoryCustomizationClassification::KnownGenerated);
    }
    let path = repo.join(aethyme_broker::GATES_CONFIG_RELPATH);
    if !path.exists() {
        return Ok(RepositoryCustomizationClassification::Missing);
    }
    let existing = std::fs::read_to_string(&path)
        .map_err(|error| format!("inspect .aethyme/gates.toml: {error}"))?;
    // Repository-owned gates already at the current schema are left byte for
    // byte unchanged by the migration, so there is nothing to resolve.
    if migrate_gates_text(&existing).is_ok_and(|migrated| migrated == existing) {
        return Ok(RepositoryCustomizationClassification::KnownGenerated);
    }
    let Some(legacy_draft) = aethyme_broker::init::draft_gate_config(repo) else {
        return Ok(RepositoryCustomizationClassification::Customized);
    };
    let current_draft = migrate_gates_text(&legacy_draft)?;
    if existing == legacy_draft || existing == current_draft {
        Ok(RepositoryCustomizationClassification::KnownGenerated)
    } else {
        Ok(RepositoryCustomizationClassification::Customized)
    }
}

fn customization_paths(mode: RepositoryMode) -> Vec<&'static str> {
    match mode {
        RepositoryMode::Canonical => {
            vec![
                "AGENTS.md",
                "CLAUDE.md",
                aethyme_broker::GATES_CONFIG_RELPATH,
            ]
        }
        RepositoryMode::LocalOnly => vec![
            aethyme_enhance::local::LOCAL_POLICY_PATH,
            aethyme_broker::GATES_CONFIG_RELPATH,
        ],
    }
}

/// Customizations found, the resolutions they need, and unresolved paths.
pub(super) type CustomizationAssessment = (
    Vec<RepositoryCustomization>,
    Vec<RepositoryResolution>,
    Vec<String>,
);

pub(super) fn assess_customizations(
    repo: &Path,
    mode: RepositoryMode,
    requested: &BTreeMap<String, RepositoryResolutionChoice>,
    blocked_paths: &BTreeSet<String>,
    migration_pending: bool,
) -> Result<CustomizationAssessment, String> {
    let mut customizations = Vec::new();
    for relative in customization_paths(mode) {
        let classification = if blocked_paths.contains(relative) {
            RepositoryCustomizationClassification::Customized
        } else if relative == aethyme_broker::GATES_CONFIG_RELPATH {
            classify_gates(repo)?
        } else {
            classify_policy(repo, relative)?
        };
        let resolution = (classification == RepositoryCustomizationClassification::Customized)
            .then(|| requested.get(relative).copied())
            .flatten();
        customizations.push(RepositoryCustomization {
            path: relative.to_string(),
            classification,
            resolution,
        });
    }
    for path in requested.keys() {
        let Some(customization) = customizations.iter().find(|item| item.path == *path) else {
            return Err(format!(
                "resolution file names unmanaged upgrade path {path}"
            ));
        };
        if customization.classification != RepositoryCustomizationClassification::Customized {
            return Err(format!(
                "resolution for {} is unnecessary because it is classified as {:?}",
                customization.path, customization.classification
            ));
        }
    }
    let mut blockers = Vec::new();
    let resolutions = customizations
        .iter()
        .filter(|item| item.classification == RepositoryCustomizationClassification::Customized)
        .map(|item| {
            let choice = item
                .resolution
                .unwrap_or(RepositoryResolutionChoice::Unresolved);
            // Without a pending migration `apply` rewrites nothing, so an
            // unresolved customization has no decision to block.
            if choice == RepositoryResolutionChoice::Unresolved && migration_pending {
                blockers.push(format!(
                    "customized policy {} requires an explicit preserve, merge, or replace resolution",
                    item.path
                ));
            }
            RepositoryResolution {
                path: item.path.clone(),
                choice,
            }
        })
        .collect::<Vec<_>>();
    for customization in &customizations {
        if customization.classification != RepositoryCustomizationClassification::Customized {
            continue;
        }
        match customization.resolution {
            Some(RepositoryResolutionChoice::Merge)
                if customization.path == aethyme_broker::GATES_CONFIG_RELPATH =>
            {
                let source = std::fs::read_to_string(repo.join(&customization.path))
                    .map_err(|error| format!("inspect {}: {error}", customization.path))?;
                if let Err(error) = migrate_gates_text(&source) {
                    blockers.push(format!(
                        "cannot merge customized {}: {error}; choose preserve or replace",
                        customization.path
                    ));
                }
            }
            Some(RepositoryResolutionChoice::Merge) => {
                let source = std::fs::read_to_string(repo.join(&customization.path))
                    .map_err(|error| format!("inspect {}: {error}", customization.path))?;
                if source.contains(aethyme_enhance::BLOCK_BEGIN)
                    || source.contains(aethyme_enhance::BLOCK_END)
                {
                    blockers.push(format!(
                        "cannot merge malformed managed markers in {}; choose preserve or replace",
                        customization.path
                    ));
                }
            }
            Some(RepositoryResolutionChoice::Replace)
                if customization.path == aethyme_broker::GATES_CONFIG_RELPATH
                    && aethyme_broker::init::draft_gate_config(repo).is_none() =>
            {
                blockers.push(format!(
                    "cannot replace {} because no supported manifest produces a gate draft; choose preserve or merge",
                    customization.path
                ));
            }
            _ => {}
        }
    }
    Ok((customizations, resolutions, blockers))
}

pub(super) fn resolved_choice(
    customizations: &[RepositoryCustomization],
    path: &str,
) -> Option<RepositoryResolutionChoice> {
    customizations
        .iter()
        .find(|item| item.path == path)
        .and_then(|item| item.resolution)
}
