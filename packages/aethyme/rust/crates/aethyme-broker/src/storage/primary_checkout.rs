//! Inspecting one primary checkout.

use super::*;

pub(super) fn inspect_primary_checkout(
    path: &Path,
    scan: crate::SizeScan,
    records: &mut crate::measurement::SizeRecords,
) -> StoragePrimaryCheckout {
    let path = normalise(path);
    let mut blockers = Vec::new();
    let repo = match GitRepo::discover(&path) {
        Ok(repo) => Some(repo),
        Err(error) => {
            blockers.push(format!("cannot inspect enrolled primary checkout: {error}"));
            None
        }
    };
    let repository_key = primary_repository_key(&path, repo.as_ref());
    let mut dirty_paths = Vec::new();
    let mut clean = false;
    let mut usable = false;
    let mut extras = Vec::new();

    if let Some(repo) = repo.as_ref() {
        match repo.main_root() {
            Ok(main_root) if normalise(&main_root) == path => usable = true,
            Ok(main_root) => blockers.push(format!(
                "enrollment path resolves to Git main checkout {}, not {}",
                main_root.display(),
                path.display()
            )),
            Err(error) => blockers.push(format!("cannot resolve primary checkout root: {error}")),
        }
        match repo.dirty_paths() {
            Ok(paths) => {
                dirty_paths = paths;
                clean = dirty_paths.is_empty();
                if !clean {
                    blockers.push(format!(
                        "checkout has uncommitted changes; refusing the whole checkout for primary artifact cleanup; shared Git storage remains inventoried ({} path(s))",
                        dirty_paths.len()
                    ));
                }
            }
            Err(error) => blockers.push(format!("cannot inspect checkout dirtiness: {error}")),
        }
        match crate::load_retention_policy(&path) {
            Ok(policy) => extras = policy.artefact_directories,
            Err(error) => blockers.push(format!(
                "cannot load this checkout's retention policy; configured artifact names are ignored: {error}"
            )),
        }
    }

    let mut artifacts = Vec::new();
    if usable {
        let Some(repo) = repo.as_ref() else {
            unreachable!("a usable primary checkout has a Git repository");
        };
        match std::fs::read_dir(&path) {
            Ok(entries) => {
                for entry in entries {
                    let entry = match entry {
                        Ok(entry) => entry,
                        Err(error) => {
                            blockers
                                .push(format!("cannot enumerate primary checkout entry: {error}"));
                            continue;
                        }
                    };
                    let raw_path = entry.path();
                    if !is_real_directory(&raw_path) {
                        continue;
                    }
                    let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                        continue;
                    };
                    if !is_artefact_directory_with_extras(&name, &extras) {
                        continue;
                    }
                    let path = normalise(&raw_path);
                    let ignored = repo.path_is_ignored(&name);
                    let tracked = match repo.is_tracked(&name) {
                        Ok(tracked) => tracked,
                        Err(error) => {
                            blockers.push(format!(
                                "cannot determine whether primary artifact {} is tracked: {error}",
                                path.display()
                            ));
                            true
                        }
                    };
                    // A session worktree can be proven idle because the broker
                    // owns its lifecycle. A primary checkout has no session and
                    // no close event, so the only honest evidence that nothing
                    // is building is that the tree itself has stopped moving. A
                    // running `cargo build` writes into `target/` continuously
                    // while leaving the checkout `clean`, because `target/` is
                    // git-ignored -- so cleanliness alone would license deleting
                    // a build out from under itself.
                    let busy = directory_modified_within(&path, PRIMARY_ARTIFACT_IDLE_MS);
                    let reclaimable = clean && ignored && !tracked && !busy;
                    let reason = if !clean {
                        "enrolled primary checkout is dirty; the whole checkout is refused".into()
                    } else if tracked {
                        "directory contains tracked files and is never a candidate".into()
                    } else if !ignored {
                        "directory is not ignored by Git and is never a candidate".into()
                    } else if busy {
                        "artifact changed recently; a build may be running against it".into()
                    } else {
                        "regenerable Git-ignored artifact in a clean enrolled primary checkout"
                            .into()
                    };
                    let estimated_bytes = observed_size(&path, scan, records);
                    let estimated_inodes = observed_inodes(&path, records);
                    artifacts.push(StoragePrimaryArtifact {
                        path,
                        name,
                        ignored,
                        tracked,
                        reclaimable,
                        estimated_bytes,
                        estimated_inodes,
                        reason,
                    });
                }
            }
            Err(error) => blockers.push(format!(
                "cannot enumerate enrolled primary checkout: {error}"
            )),
        }
    }
    let git_storage = repo
        .as_ref()
        .filter(|_| usable)
        .map_or_else(Vec::new, |repo| match repo.git_common_dir() {
            Ok(common) => inspect_git_storage(&common, scan, records),
            Err(error) => {
                blockers.push(format!(
                    "shared Git storage could not be inventoried: {error}"
                ));
                Vec::new()
            }
        });
    artifacts.sort_by(|left, right| left.path.cmp(&right.path));
    StoragePrimaryCheckout {
        path,
        repository_key,
        clean,
        dirty_paths,
        artifacts,
        git_storage,
        blockers,
    }
}

fn primary_repository_key(path: &Path, repo: Option<&GitRepo>) -> String {
    let Some(repo) = repo else {
        return path.to_string_lossy().into_owned();
    };
    let Ok(common) = repo.git_common_dir() else {
        return path.to_string_lossy().into_owned();
    };
    crate::host_state::repository_key(path, Some(&common))
}
