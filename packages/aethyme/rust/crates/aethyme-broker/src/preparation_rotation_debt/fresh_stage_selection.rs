//! Which fresh stage intent applies.

use super::*;

pub(super) fn select_fresh_stage_intent(
    root: &File,
    debt: &RotationDebt,
    allow_legacy_adoption: bool,
) -> io::Result<FreshStageIntent> {
    let current_name = component(&debt.repository)?;
    let retired_name = component(debt.retired_component())?;
    let current = directory_identity_at(root.as_raw_fd(), &current_name)?;
    let retired = directory_identity_at(root.as_raw_fd(), &retired_name)?;
    let source = match (&current, &retired) {
        (Some(current), None)
            if current.same_directory(&debt.original_store)
                && current.same_filesystem(&debt.cache_root) =>
        {
            if allow_legacy_adoption && !has_exact_tree_witness(root, debt)? {
                return Err(invalid_record(
                    "legacy same-identity cache has no committed original-tree proof",
                ));
            }
            FreshStageSource::CanonicalOriginal
        }
        (None, Some(retired))
            if retired.same_directory(&debt.original_store)
                && retired.same_filesystem(&debt.cache_root) =>
        {
            FreshStageSource::RetiredOriginal
        }
        (Some(current), None)
            if allow_legacy_adoption
                && !current.same_directory(&debt.original_store)
                && current.same_filesystem(&debt.cache_root) =>
        {
            let directory = open_directory_at(root.as_raw_fd(), &current_name)?;
            if !directory_is_empty(&directory)? {
                return Err(invalid_record(
                    "legacy replacement cache is not an empty directory",
                ));
            }
            let intent = FreshStageIntent::new(
                debt,
                FreshStageSource::LegacyAdoption,
                Some(current.clone()),
            );
            intent.validate(debt)?;
            return Ok(intent);
        }
        _ => {
            return Err(invalid_record(
                "rotation state is ambiguous before fresh-stage intent",
            ));
        }
    };
    let intent = FreshStageIntent::new(debt, source, None);
    intent.validate(debt)?;
    Ok(intent)
}

fn has_exact_tree_witness(root: &File, debt: &RotationDebt) -> io::Result<bool> {
    let current_name = component(&debt.repository)?;
    let current = open_directory_at(root.as_raw_fd(), &current_name)?;
    let witness_name = debt.tree_witness_component()?;
    let expected = encode(debt)?;
    Ok(read_component(current.as_raw_fd(), &witness_name)?
        .is_some_and(|witness| witness.bytes == expected))
}
