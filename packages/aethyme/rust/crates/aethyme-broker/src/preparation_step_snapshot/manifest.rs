//! Reading a manifest and restoring.

use super::*;

pub(super) fn read_manifest(snapshot: &Path) -> Option<Manifest> {
    let path = snapshot.join(MANIFEST_FILE);
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > 1024 * 1024 {
        return None;
    }
    let manifest = serde_json::from_slice::<Manifest>(&fs::read(path).ok()?).ok()?;
    (manifest.schema_version == MANIFEST_SCHEMA).then_some(manifest)
}

/// Whether any component of `relative` under `root` is a symlink or a
/// non-directory, so a clone never lands through one.
fn path_escapes_through_link(root: &Path, relative: &Path) -> io::Result<bool> {
    let mut current = root.to_path_buf();
    for component in relative.components() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => return Ok(true),
            Ok(metadata) if !metadata.is_dir() && current != root.join(relative) => {
                return Ok(true);
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        }
    }
    Ok(false)
}

/// Clone the snapshot for `key` into `root`, all outputs or none.
pub(crate) fn restore(
    store: &Path,
    key: &str,
    step: &PreparationStep,
    root: &Path,
) -> RestoreOutcome {
    let snapshot = snapshots_dir(store).join(key);
    let Ok(metadata) = fs::symlink_metadata(&snapshot) else {
        return RestoreOutcome::Miss(MissReason::Absent);
    };
    if !metadata.is_dir() {
        return RestoreOutcome::Miss(MissReason::Invalid);
    }
    let valid = read_manifest(&snapshot)
        .is_some_and(|manifest| manifest.key == key && manifest.outputs == step.outputs);
    if !valid {
        return RestoreOutcome::Miss(MissReason::Invalid);
    }
    let sources = step
        .outputs
        .iter()
        .map(|output| snapshot.join(DATA_DIR).join(trimmed(output)))
        .collect::<Vec<_>>();
    if sources
        .iter()
        .any(|source| fs::symlink_metadata(source).is_err())
    {
        return RestoreOutcome::Miss(MissReason::Invalid);
    }
    let destinations = step
        .outputs
        .iter()
        .map(|output| root.join(trimmed(output)))
        .collect::<Vec<_>>();
    for (output, destination) in step.outputs.iter().zip(&destinations) {
        match path_escapes_through_link(root, Path::new(trimmed(output))) {
            Ok(false) => {}
            Ok(true) | Err(_) => return RestoreOutcome::Miss(MissReason::Invalid),
        }
        if fs::symlink_metadata(destination).is_ok() {
            return RestoreOutcome::Miss(MissReason::OutputsPresent);
        }
    }
    let started = Instant::now();
    let mut placed: Vec<&PathBuf> = Vec::new();
    for (source, destination) in sources.iter().zip(&destinations) {
        let result = place(source, destination);
        match result {
            Ok(()) => placed.push(destination),
            Err(_) => {
                for done in placed {
                    remove_best_effort(done);
                }
                return RestoreOutcome::Miss(MissReason::CloneFailed);
            }
        }
    }
    RestoreOutcome::Restored {
        elapsed: started.elapsed(),
    }
}
