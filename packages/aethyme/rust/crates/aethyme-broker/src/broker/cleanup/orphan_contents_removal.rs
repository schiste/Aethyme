//! Removing the contents of one authorized orphan directory.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn remove_orphan_directory_contents(
    root: &PinnedOrphanRoot,
    directory: &File,
    relative_directory: &str,
    bindings: &mut Vec<OrphanDirectoryBinding>,
    entries: &std::collections::BTreeMap<String, OrphanResidueEntry>,
    proof: &crate::events::FinishCleanupRecoveryProof,
    budget: &mut OrphanResidueBudget,
) -> Result<OrphanRemovePass, String> {
    if budget.check_deadline().is_err() {
        return Err(
            "orphan residue removal exceeded its time budget; preserved the remainder".into(),
        );
    }
    ensure_orphan_directory_bindings(root, bindings)?;
    let names = read_orphan_directory_names(directory.as_raw_fd(), budget)?;
    for name in &names {
        let relative = relative_orphan_path(relative_directory, name);
        if !entries.contains_key(&relative) {
            return Ok(OrphanRemovePass::Retry);
        }
    }

    for directories_first in [true, false] {
        for name in &names {
            if budget.check_deadline().is_err() {
                return Err(
                    "orphan residue removal exceeded its time budget; preserved the remainder"
                        .into(),
                );
            }
            let relative = relative_orphan_path(relative_directory, name);
            let entry = entries
                .get(&relative)
                .expect("directory listing was checked against the snapshot");
            let is_directory = entry.kind == OrphanResidueKind::Directory;
            if is_directory != directories_first {
                continue;
            }
            ensure_orphan_directory_bindings(root, bindings)?;
            let current = stat_at(directory.as_raw_fd(), &entry.name)
                .map_err(|error| format!("cannot recheck residue path {relative}: {error}"))?;
            let Some(current) = current else {
                continue;
            };
            if (current.device, current.inode) != (entry.device, entry.inode)
                || orphan_kind(current.mode) != entry.kind
                || current.device != root.identity.0
            {
                return Err(format!(
                    "residue path {relative} changed after verification; preserved it"
                ));
            }
            if is_directory {
                let child =
                    open_directory_at(directory.as_raw_fd(), &entry.name).map_err(|error| {
                        format!("cannot safely reopen residue directory {relative}: {error}")
                    })?;
                let child_metadata = child.metadata().map_err(|error| {
                    format!("cannot inspect reopened residue directory {relative}: {error}")
                })?;
                if unix_file_identity(&child_metadata) != (entry.device, entry.inode)
                    || filesystem_identity(child.as_raw_fd()).map_err(|error| error.to_string())?
                        != root.filesystem_identity
                    || mount_identity(child.as_raw_fd()).map_err(|error| error.to_string())?
                        != root.mount_identity
                {
                    return Err(format!(
                        "residue directory {relative} changed identity or crossed a mount; preserved it"
                    ));
                }
                bindings.push(OrphanDirectoryBinding {
                    parent_fd: directory.as_raw_fd(),
                    name: entry.name.clone(),
                    identity: (entry.device, entry.inode),
                });
                let outcome = remove_orphan_directory_contents(
                    root, &child, &relative, bindings, entries, proof, budget,
                );
                bindings.pop();
                if outcome? == OrphanRemovePass::Retry {
                    return Ok(OrphanRemovePass::Retry);
                }
                ensure_orphan_directory_bindings(root, bindings)?;
                let current = stat_at(directory.as_raw_fd(), &entry.name).map_err(|error| {
                    format!("cannot recheck residue directory {relative}: {error}")
                })?;
                if current.is_some_and(|current| {
                    (current.device, current.inode) != (entry.device, entry.inode)
                        || orphan_kind(current.mode) != OrphanResidueKind::Directory
                }) {
                    return Err(format!(
                        "residue directory {relative} changed before unlink; preserved it"
                    ));
                }
                match unlink_orphan_entry(directory.as_raw_fd(), &entry.name, true) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {
                        return Ok(OrphanRemovePass::Retry);
                    }
                    Err(error) => {
                        return Err(format!(
                            "cannot remove verified residue directory {relative}: {error}"
                        ));
                    }
                }
            } else {
                match entry.kind {
                    OrphanResidueKind::RegularFile => {
                        if let Some(expected) = entry.tracked_object_id.as_deref() {
                            if let Some(expected_executable) = entry.tracked_executable
                                && (current.mode & 0o111 != 0) != expected_executable
                            {
                                return Err(format!(
                                    "tracked path {relative} changed executable mode during removal; preserved it"
                                ));
                            }
                            if hash_regular_file_at(
                                root,
                                directory.as_raw_fd(),
                                &entry.name,
                                current,
                                expected.len(),
                                budget.deadline,
                            )? != expected
                            {
                                return Err(format!(
                                    "tracked path {relative} changed during removal; preserved it"
                                ));
                            }
                        } else if let Some(expected) = entry.pointer_sha256.as_deref() {
                            let bytes = read_bounded_regular_file_at(
                                root,
                                directory.as_raw_fd(),
                                &entry.name,
                                current,
                                WORKTREE_OWNERSHIP_WITNESS_MAX_BYTES,
                            )?;
                            if format!("{:x}", sha2::Sha256::digest(&bytes)) != expected
                                || !git_pointer_matches_proof(&bytes, proof)
                            {
                                return Err(
                                    "the .git pointer changed during removal; preserved it".into(),
                                );
                            }
                        } else {
                            verify_regular_file_mount(
                                root,
                                directory.as_raw_fd(),
                                &entry.name,
                                current,
                            )?;
                        }
                    }
                    OrphanResidueKind::Symlink => {
                        if let Some(expected) = entry.tracked_object_id.as_deref()
                            && hash_symlink_at(
                                root,
                                directory.as_raw_fd(),
                                &entry.name,
                                current,
                                expected.len(),
                            )? != expected
                        {
                            return Err(format!(
                                "tracked symlink {relative} changed during removal; preserved it"
                            ));
                        }
                    }
                    OrphanResidueKind::Directory | OrphanResidueKind::Special => {
                        return Err(format!(
                            "unsafe residue type at {relative}; preserved it for inspection"
                        ));
                    }
                }
                ensure_orphan_directory_bindings(root, bindings)?;
                match unlink_orphan_entry(directory.as_raw_fd(), &entry.name, false) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(format!(
                            "cannot remove verified residue {relative}: {error}"
                        ));
                    }
                }
            }
        }
    }
    Ok(OrphanRemovePass::Complete)
}
