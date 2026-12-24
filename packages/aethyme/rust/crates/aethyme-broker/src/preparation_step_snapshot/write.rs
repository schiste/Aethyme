//! Writing and pruning snapshots.

use super::*;

/// Publish a snapshot of the step's finished outputs under `key`.
pub(crate) fn write(
    store: &Path,
    key: &str,
    step: &PreparationStep,
    root: &Path,
) -> io::Result<WriteOutcome> {
    let directory = snapshots_dir(store);
    package_store::ensure_real_directory(&directory)?;
    let published = directory.join(key);
    if fs::symlink_metadata(&published).is_ok() {
        return Ok(WriteOutcome::AlreadyPresent);
    }
    remove_stale_temporaries(&directory);
    let started = Instant::now();
    let temporary = directory.join(format!(".tmp-{}", unique_suffix()));
    fs::create_dir(&temporary)?;
    let built = (|| -> io::Result<()> {
        for output in &step.outputs {
            let destination = temporary.join(DATA_DIR).join(trimmed(output));
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            clone_tree(&root.join(trimmed(output)), &destination)?;
        }
        let manifest = Manifest {
            schema_version: MANIFEST_SCHEMA,
            key: key.to_owned(),
            step: step.name.clone(),
            outputs: step.outputs.clone(),
            created_ms: now_ms(),
        };
        fs::write(
            temporary.join(MANIFEST_FILE),
            serde_json::to_vec(&manifest).map_err(io::Error::other)?,
        )
    })();
    if let Err(error) = built {
        remove_best_effort(&temporary);
        return Err(error);
    }
    match fs::rename(&temporary, &published) {
        Ok(()) => {}
        Err(_) if fs::symlink_metadata(&published).is_ok() => {
            // A concurrent preparation published the same key first.
            remove_best_effort(&temporary);
            return Ok(WriteOutcome::AlreadyPresent);
        }
        Err(error) => {
            remove_best_effort(&temporary);
            return Err(error);
        }
    }
    let pruned = prune(&directory, &step.name, key);
    Ok(WriteOutcome::Written {
        elapsed: started.elapsed(),
        pruned,
    })
}

fn remove_stale_temporaries(directory: &Path) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with(".tmp-") {
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > STALE_TEMPORARY_AGE);
        if stale {
            remove_best_effort(&entry.path());
        }
    }
}

/// Remove all but the newest [`SNAPSHOTS_KEPT_PER_STEP`] snapshots of `step`,
/// never `keep`. Returns how many were removed.
fn prune(directory: &Path, step: &str, keep: &str) -> usize {
    let Ok(entries) = fs::read_dir(directory) else {
        return 0;
    };
    let mut same_step = entries
        .flatten()
        .filter_map(|entry| {
            let manifest = read_manifest(&entry.path())?;
            (manifest.step == step).then(|| (manifest.created_ms, manifest.key, entry.path()))
        })
        .collect::<Vec<_>>();
    same_step.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    let mut removed = 0;
    for (_, key, path) in same_step.into_iter().skip(SNAPSHOTS_KEPT_PER_STEP) {
        if key != keep && remove_any(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}
