//! Applying the chosen migration to policy and gates.

use super::*;

fn migrate_policy_file(
    repo: &Path,
    relative: &str,
    classification: RepositoryCustomizationClassification,
    resolution: Option<RepositoryResolutionChoice>,
) -> Result<(), String> {
    let path = repo.join(relative);
    let generated = aethyme_enhance::agents::render_agents_document(Some(repo))?;
    let managed = marked_policy(&generated);
    let existing = match std::fs::read_to_string(&path) {
        Ok(existing) => existing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("read policy {relative}: {error}")),
    };
    let updated = match classification {
        RepositoryCustomizationClassification::Missing
        | RepositoryCustomizationClassification::KnownGenerated => format!("{managed}\n"),
        RepositoryCustomizationClassification::ManagedBlock => {
            aethyme_enhance::render::splice_generated_block(&existing, &managed)
        }
        RepositoryCustomizationClassification::Customized => match resolution {
            Some(RepositoryResolutionChoice::Preserve) => return Ok(()),
            Some(RepositoryResolutionChoice::Merge) => {
                if existing.contains(aethyme_enhance::BLOCK_BEGIN)
                    || existing.contains(aethyme_enhance::BLOCK_END)
                {
                    return Err(format!(
                        "cannot merge malformed managed markers in {relative}; choose preserve or replace"
                    ));
                }
                let mut merged = existing.trim_end().to_string();
                if !merged.is_empty() {
                    merged.push_str("\n\n");
                }
                merged.push_str(&managed);
                merged.push('\n');
                merged
            }
            Some(RepositoryResolutionChoice::Replace) => format!("{managed}\n"),
            Some(RepositoryResolutionChoice::Unresolved) | None => {
                return Err(format!("unresolved customized policy {relative}"));
            }
        },
    };
    atomic_write(&path, updated.as_bytes())
}

pub(super) fn migrate_gates_file(
    repo: &Path,
    classification: RepositoryCustomizationClassification,
    resolution: Option<RepositoryResolutionChoice>,
) -> Result<(), String> {
    if yaml_gates_path(repo).is_some() {
        // Never rewrite YAML (#1223); yaml_config_blockers refused anything
        // this migration would have changed.
        return Ok(());
    }
    let path = repo.join(aethyme_broker::GATES_CONFIG_RELPATH);
    let source = match classification {
        RepositoryCustomizationClassification::Missing => {
            let Some(draft) = aethyme_broker::init::draft_gate_config(repo) else {
                return Ok(());
            };
            draft
        }
        RepositoryCustomizationClassification::KnownGenerated => std::fs::read_to_string(&path)
            .map_err(|error| format!("read .aethyme/gates.toml: {error}"))?,
        RepositoryCustomizationClassification::Customized => match resolution {
            Some(RepositoryResolutionChoice::Preserve) => return Ok(()),
            Some(RepositoryResolutionChoice::Merge) => std::fs::read_to_string(&path)
                .map_err(|error| format!("read .aethyme/gates.toml: {error}"))?,
            Some(RepositoryResolutionChoice::Replace) => {
                aethyme_broker::init::draft_gate_config(repo).ok_or_else(|| {
                    "cannot replace gates.toml because no supported manifests produce a gate draft"
                        .to_string()
                })?
            }
            Some(RepositoryResolutionChoice::Unresolved) | None => {
                return Err("unresolved customized policy .aethyme/gates.toml".into());
            }
        },
        RepositoryCustomizationClassification::ManagedBlock => unreachable!(),
    };
    let migrated = migrate_gates_text(&source)?;
    atomic_write(&path, migrated.as_bytes())?;
    aethyme_broker::load_gates(repo)
        .map(|_| ())
        .map_err(|error| format!("migrated gates.toml is invalid: {error}"))
}

pub(super) fn apply_customization_migrations(
    repo: &Path,
    mode: RepositoryMode,
    customizations: &[RepositoryCustomization],
) -> Result<(), String> {
    let gates = customizations
        .iter()
        .find(|item| item.path == aethyme_broker::GATES_CONFIG_RELPATH)
        .expect("gates customization is always assessed");
    migrate_gates_file(repo, gates.classification, gates.resolution)?;
    match mode {
        RepositoryMode::Canonical => {
            aethyme_enhance::deploy::deploy_supporting_artifacts(repo, true)?;
        }
        RepositoryMode::LocalOnly => {
            aethyme_enhance::local::deploy_supporting_artifacts(repo, true)?;
        }
    }
    for customization in customizations {
        if customization.path == aethyme_broker::GATES_CONFIG_RELPATH {
            continue;
        }
        migrate_policy_file(
            repo,
            &customization.path,
            customization.classification,
            resolved_choice(customizations, &customization.path),
        )?;
    }
    Ok(())
}
