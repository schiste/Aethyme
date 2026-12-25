//! The inventory of ignored paths in a checkout.

use super::*;

pub(super) fn ignored_inventory(
    checkout: &GitRepo,
    worktree: &Path,
    policy: &crate::AutoCleanupPolicy,
    session_id: i64,
    deadline: Option<Instant>,
) -> Result<(Vec<IgnoredPath>, Vec<ArchivedFile>), BrokerOpError> {
    let refuse = |reason: String| BrokerOpError::CleanupResolveRefused {
        id: session_id,
        reason,
    };
    let mut roots = Vec::new();
    // Git lists a directory that holds only files ignored by a pattern as
    // the directory and again as each file and nested directory in it.
    // Sorted, a directory comes before everything under it, so its walk
    // takes (and bounds) each file once; a listed file is skipped only when
    // that exact path was taken.
    let mut preserved = std::collections::BTreeMap::<String, ArchivedFile>::new();
    let mut expanded = Vec::<String>::new();
    let mut duplicates = 0_usize;
    let mut preserved_directory_budget = PreservedDirectoryBudget::default();
    check_archive_deadline(deadline, "ignored-path inventory").map_err(refuse)?;
    let mut listed = checkout.ignored_paths_readonly()?;
    listed.sort_unstable();
    let listed_count = listed.len();
    listed.dedup();
    duplicates += listed_count - listed.len();
    for relative in listed {
        check_archive_deadline(deadline, "ignored-path inventory").map_err(refuse)?;
        let trimmed = relative.trim_end_matches('/');
        if !is_contained_relative(trimmed) {
            return Err(refuse(format!(
                "Git reported an ignored path outside the worktree: {relative:?}"
            )));
        }
        if preserved.contains_key(&relative) {
            duplicates += 1;
            continue;
        }
        let full = worktree.join(trimmed);
        let metadata = std::fs::symlink_metadata(&full).map_err(|error| io_error(&full, error))?;
        let file_type = metadata.file_type();
        if !metadata.is_dir() && !metadata.is_file() && !file_type.is_symlink() {
            return Err(refuse(format!(
                "ignored path {relative} is a special file, which an archive cannot preserve"
            )));
        }
        if relative.ends_with('/') && (!metadata.is_dir() || file_type.is_symlink()) {
            return Err(refuse(format!(
                "Git listed ignored path {relative} as a directory, but it is not one"
            )));
        }
        let classification = match crate::auto_cleanup::classify_ignored_for_recovery(
            worktree, &relative, policy,
        )
        .map_err(refuse)?
        {
            crate::auto_cleanup::RecoveryIgnoredClassification::DisposableDirectory => {
                if !metadata.is_dir() || file_type.is_symlink() {
                    return Err(refuse(format!(
                        "ignored path {relative} was classified as a directory but is not one"
                    )));
                }
                IgnoredPathClassification::DisposableDirectory
            }
            crate::auto_cleanup::RecoveryIgnoredClassification::DisposableOutput => {
                if metadata.is_dir() && !file_type.is_symlink() {
                    IgnoredPathClassification::DisposableDirectory
                } else {
                    IgnoredPathClassification::DisposableOutput
                }
            }
            crate::auto_cleanup::RecoveryIgnoredClassification::Preserve(_)
                if metadata.is_dir()
                    && !file_type.is_symlink()
                    && ARCHIVE_IGNORED_DIRECTORIES.with(std::cell::Cell::get) =>
            {
                // An ignored directory nothing catalogues as regenerable:
                // every file in it is archived (a link as the link), so the
                // plan preserves the directory instead of refusing the
                // whole checkout.
                if expanded.iter().any(|parent| {
                    trimmed
                        .strip_prefix(parent.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
                }) {
                    // The walk of that directory took everything in here.
                    duplicates += 1;
                    continue;
                }
                for file in preserved_ignored_directory_files(
                    worktree,
                    trimmed,
                    deadline,
                    &mut preserved_directory_budget,
                )
                .map_err(refuse)?
                {
                    preserved.insert(file.path.clone(), file);
                }
                expanded.push(trimmed.to_owned());
                continue;
            }
            crate::auto_cleanup::RecoveryIgnoredClassification::Preserve(_) => {
                let Some(file) = describe_untracked_until(&full, &relative, deadline)
                    .map_err(|error| io_error(&full, error))?
                else {
                    return Err(refuse(format!(
                        "ignored path {relative} is neither a regular file nor a symbolic link"
                    )));
                };
                preserved.insert(file.path.clone(), file);
                continue;
            }
            crate::auto_cleanup::RecoveryIgnoredClassification::StrictRefusal => {
                return Err(refuse(format!(
                    "strict cleanup requires no ignored leftovers; remove {relative} manually or review an explicit discard"
                )));
            }
        };
        roots.push(IgnoredPath {
            path: relative,
            classification,
        });
    }
    // One occurrence per path dropped.
    for _ in 0..duplicates {
        crate::phase_telemetry::add(
            "recovery_archive_ignored_duplicates_dropped",
            Duration::ZERO,
        );
    }
    roots.extend(preserved.keys().map(|path| IgnoredPath {
        path: path.clone(),
        classification: IgnoredPathClassification::PreservedFile,
    }));
    roots.sort_by(|left, right| left.path.cmp(&right.path));
    let files = preserved.into_values().collect::<Vec<_>>();
    let opaque_directories = roots
        .iter()
        .filter(|root| root.classification == IgnoredPathClassification::DisposableDirectory)
        .map(|root| root.path.trim_end_matches('/').to_owned())
        .collect::<std::collections::BTreeSet<_>>();
    reject_unarchivable_special_nodes(worktree, &opaque_directories, deadline).map_err(refuse)?;
    Ok((roots, files))
}
