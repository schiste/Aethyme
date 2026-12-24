//! Placement over worktree candidates.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn plan_slot_placement_for_worktree_candidates_with<VolumeRefusal, HeadroomRefusal>(
    main_root: &Path,
    namespace: &str,
    worktree_roots: &[(PathBuf, crate::WorktreeRootSource)],
    temp_root: &Path,
    repository_key: &str,
    strict_override: bool,
    mut volume_refusal: VolumeRefusal,
    mut headroom_refusal: HeadroomRefusal,
) -> SlotPlacement
where
    VolumeRefusal: FnMut(&Path) -> Option<String>,
    HeadroomRefusal: FnMut(&Path) -> Option<String>,
{
    let mut candidates = worktree_roots
        .iter()
        .map(|(root, _)| root.join(".aethyme/run").join(namespace))
        .collect::<Vec<_>>();
    if !strict_override {
        candidates.push(
            temp_root
                .join("aethyme-run")
                .join(repository_key)
                .join(namespace),
        );
    }
    candidates.dedup();

    let preferred = candidates.first().cloned();
    let mut refusals = Vec::new();
    let resolved_main_root = match crate::broker::lifecycle::canonical_prefix(main_root) {
        Ok(root) => root,
        Err(reason) => {
            let reason = format!(
                "cannot safely resolve repository root {}: {reason}",
                main_root.display()
            );
            return SlotPlacement {
                directory: main_root.to_path_buf(),
                inside_repository: true,
                preferred,
                refusals: vec![reason.clone()],
                blocking_refusal: Some(reason),
            };
        }
    };
    for candidate in candidates {
        let directory = match crate::broker::lifecycle::canonical_prefix(&candidate) {
            Ok(directory) => directory,
            Err(reason) => {
                let refusal = format!(
                    "{} cannot be safely resolved before slot creation: {reason}",
                    candidate.display()
                );
                refusals.push(refusal.clone());
                if strict_override {
                    return SlotPlacement {
                        directory: candidate,
                        inside_repository: true,
                        preferred,
                        refusals,
                        blocking_refusal: Some(refusal),
                    };
                }
                continue;
            }
        };
        if directory.starts_with(&resolved_main_root) {
            let reason = format!(
                "{} resolves inside repository {}",
                directory.display(),
                resolved_main_root.display()
            );
            refusals.push(reason.clone());
            if strict_override {
                return SlotPlacement {
                    directory,
                    inside_repository: true,
                    preferred,
                    refusals,
                    blocking_refusal: Some(reason),
                };
            }
            continue;
        }
        if let Some(reason) = volume_refusal(&directory) {
            let refusal = format!("{}: {reason}", directory.display());
            refusals.push(refusal.clone());
            if strict_override {
                return SlotPlacement {
                    directory,
                    inside_repository: false,
                    preferred,
                    refusals,
                    blocking_refusal: Some(refusal),
                };
            }
            continue;
        }
        if let Some(reason) = headroom_refusal(&directory) {
            let refusal = format!("{}: {reason}", directory.display());
            refusals.push(refusal.clone());
            if strict_override {
                return SlotPlacement {
                    directory,
                    inside_repository: false,
                    preferred,
                    refusals,
                    blocking_refusal: Some(refusal),
                };
            }
            continue;
        }
        return SlotPlacement {
            directory,
            inside_repository: false,
            preferred: None,
            refusals,
            blocking_refusal: None,
        };
    }
    repository_fallback_slot_placement(main_root, namespace, preferred, refusals, |directory| {
        headroom_refusal(directory)
    })
}
