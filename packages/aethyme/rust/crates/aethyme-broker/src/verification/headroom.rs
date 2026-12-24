//! Fallback placement and slot headroom.

use super::*;

pub(super) fn repository_fallback_slot_placement(
    main_root: &Path,
    namespace: &str,
    preferred: Option<PathBuf>,
    mut refusals: Vec<String>,
    mut headroom_refusal: impl FnMut(&Path) -> Option<String>,
) -> SlotPlacement {
    let directory = main_root.join(".aethyme/run").join(namespace);
    let blocking_refusal = headroom_refusal(&directory).map(|reason| {
        let refusal = format!("{}: {reason}", directory.display());
        refusals.push(refusal.clone());
        refusal
    });
    SlotPlacement {
        directory,
        inside_repository: true,
        preferred,
        refusals,
        blocking_refusal,
    }
}

pub(super) fn slot_headroom_refusal(main_root: &Path, directory: &Path) -> Option<String> {
    let nearest_directory = directory.ancestors().find(|ancestor| ancestor.exists())?;
    if !nearest_directory.is_dir() {
        return Some(format!(
            "{} is not a directory",
            nearest_directory.display()
        ));
    }
    let available = crate::disk_headroom::available_headroom_at_or_above_for(main_root, directory)?;
    crate::disk_headroom::refusal_with_headroom(
        Some(available.bytes),
        available.inodes,
        crate::DEFAULT_GATE_HEADROOM_BYTES,
        crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
    )
}
