//! Validating the source and state of a fresh stage.

use super::*;

pub(super) fn validate_fresh_stage_source(
    root: &File,
    intent: &FreshStageIntent,
) -> io::Result<()> {
    intent.validate(&intent.debt)?;
    let stage_name = RotationDebt::fresh_stage_component(&intent.debt.repository)?;
    let current_name = component(&intent.debt.repository)?;
    let retired_name = component(intent.debt.retired_component())?;
    let current = directory_identity_at(root.as_raw_fd(), &current_name)?;
    let retired = directory_identity_at(root.as_raw_fd(), &retired_name)?;
    match (&intent.source, &intent.adopted_identity, current, retired) {
        (FreshStageSource::CanonicalOriginal, None, Some(current), None)
            if current.same_directory(&intent.debt.original_store) => {}
        (FreshStageSource::RetiredOriginal, None, None, Some(retired))
            if retired.same_directory(&intent.debt.original_store) => {}
        (FreshStageSource::LegacyAdoption, Some(expected), Some(current), None)
            if current.same_directory(expected) =>
        {
            let directory = open_directory_at(root.as_raw_fd(), &current_name)?;
            if !directory_is_empty(&directory)? {
                return Err(invalid_record(
                    "legacy replacement cache is no longer empty",
                ));
            }
            if entry_exists(root.as_raw_fd(), &stage_name)? {
                return Err(invalid_record("legacy replacement has an unexpected stage"));
            }
        }
        _ => {
            return Err(invalid_record(
                "fresh-stage predecessor changed before staging",
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_fresh_stage_state(root: &File, proof: &FreshStageProof) -> io::Result<()> {
    proof.validate(&proof.debt)?;
    let stage_name = RotationDebt::fresh_stage_component(&proof.debt.repository)?;
    let current_name = component(&proof.debt.repository)?;
    let retired_name = component(proof.debt.retired_component())?;
    let current = directory_identity_at(root.as_raw_fd(), &current_name)?;
    let retired = directory_identity_at(root.as_raw_fd(), &retired_name)?;
    let stage = directory_identity_at(root.as_raw_fd(), &stage_name)?;
    match proof.source {
        FreshStageSource::LegacyAdoption => {
            if stage.is_some()
                || retired.is_some()
                || !current
                    .as_ref()
                    .is_some_and(|identity| identity.same_directory(&proof.fresh_store))
            {
                return Err(invalid_record(
                    "adopted fresh-store proof no longer matches",
                ));
            }
            let directory = open_directory_at(root.as_raw_fd(), &current_name)?;
            if !directory_is_empty(&directory)? {
                return Err(invalid_record("adopted fresh store is no longer empty"));
            }
        }
        FreshStageSource::CanonicalOriginal | FreshStageSource::RetiredOriginal => {
            match (current.as_ref(), retired.as_ref(), stage.as_ref()) {
                (Some(current), None, Some(stage))
                    if current.same_directory(&proof.debt.original_store)
                        && stage.same_directory(&proof.fresh_store) =>
                {
                    let directory = open_directory_at(root.as_raw_fd(), &stage_name)?;
                    if !directory_is_empty(&directory)? {
                        return Err(invalid_record("staged replacement is not empty"));
                    }
                }
                (None, Some(retired), Some(stage))
                    if retired.same_directory(&proof.debt.original_store)
                        && stage.same_directory(&proof.fresh_store) =>
                {
                    let directory = open_directory_at(root.as_raw_fd(), &stage_name)?;
                    if !directory_is_empty(&directory)? {
                        return Err(invalid_record("staged replacement is not empty"));
                    }
                }
                (None, None, Some(stage)) if stage.same_directory(&proof.fresh_store) => {
                    let directory = open_directory_at(root.as_raw_fd(), &stage_name)?;
                    if !directory_is_empty(&directory)? {
                        return Err(invalid_record("staged replacement is not empty"));
                    }
                }
                (Some(current), None, None) if current.same_directory(&proof.fresh_store) => {
                    let directory = open_directory_at(root.as_raw_fd(), &current_name)?;
                    if !directory_is_empty(&directory)? {
                        return Err(invalid_record("installed fresh cache is not empty"));
                    }
                }
                _ => {
                    return Err(invalid_record(
                        "staged fresh-store proof conflicts with paths",
                    ));
                }
            }
        }
    }
    Ok(())
}
