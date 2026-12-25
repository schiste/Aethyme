//! Inventorying orphan residue against its proof.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn collect_orphan_residue(
    root: &PinnedOrphanRoot,
    directory: &File,
    relative_directory: &str,
    proof: &crate::events::FinishCleanupRecoveryProof,
    tracked_files: &std::collections::BTreeMap<String, crate::git::GitTreeFile>,
    budget: &mut OrphanResidueBudget,
    entries: &mut std::collections::BTreeMap<String, OrphanResidueEntry>,
) -> Result<(), String> {
    budget.check_deadline()?;
    let directory_metadata = directory
        .metadata()
        .map_err(|error| format!("cannot inspect pinned residue directory: {error}"))?;
    if !directory_metadata.is_dir()
        || directory_metadata.dev() != root.identity.0
        || filesystem_identity(directory.as_raw_fd()).map_err(|error| error.to_string())?
            != root.filesystem_identity
        || mount_identity(directory.as_raw_fd()).map_err(|error| error.to_string())?
            != root.mount_identity
    {
        return Err("residue directory crosses a volume or mount; preserved it".into());
    }
    let names = read_orphan_directory_names(directory.as_raw_fd(), budget)?;
    for name in names {
        budget.check_deadline()?;
        budget.retain_path(relative_directory, &name)?;
        let relative = relative_orphan_path(relative_directory, &name);
        let depth = relative.bytes().filter(|byte| *byte == b'/').count() + 1;
        if depth > MAX_ORPHAN_RESIDUE_DEPTH {
            return Err(format!(
                "orphan residue exceeds the {MAX_ORPHAN_RESIDUE_DEPTH}-level safety limit"
            ));
        }
        let name_c = c_name(std::ffi::OsStr::new(&name))
            .map_err(|error| format!("invalid residue path component: {error}"))?;
        let Some(metadata) = stat_at(directory.as_raw_fd(), &name_c)
            .map_err(|error| format!("cannot inspect residue entry {relative}: {error}"))?
        else {
            continue;
        };
        if metadata.device != root.identity.0 {
            return Err(format!(
                "residue path {relative} crosses onto another volume"
            ));
        }
        let under_ignored_prefix =
            path_is_under_disposable_prefix(&relative, &proof.disposable_ignored_root_prefixes);
        let kind = orphan_kind(metadata.mode);
        let mut entry = OrphanResidueEntry {
            name: name_c.clone(),
            kind,
            device: metadata.device,
            inode: metadata.inode,
            tracked_object_id: None,
            tracked_executable: None,
            pointer_sha256: None,
        };
        match kind {
            OrphanResidueKind::Directory => {
                if !under_ignored_prefix
                    && !tracked_tree_contains_directory(tracked_files, &relative, budget.deadline)?
                {
                    return Err(format!(
                        "unverified directory {relative} remains; preserved it for inspection"
                    ));
                }
                let child = open_directory_at(directory.as_raw_fd(), &name_c).map_err(|error| {
                    format!("cannot safely open residue directory {relative}: {error}")
                })?;
                let opened = child.metadata().map_err(|error| {
                    format!("cannot inspect opened residue directory {relative}: {error}")
                })?;
                if unix_file_identity(&opened) != (metadata.device, metadata.inode)
                    || filesystem_identity(child.as_raw_fd()).map_err(|error| error.to_string())?
                        != root.filesystem_identity
                    || mount_identity(child.as_raw_fd()).map_err(|error| error.to_string())?
                        != root.mount_identity
                {
                    return Err(format!(
                        "residue directory {relative} changed identity or crossed a mount; preserved it"
                    ));
                }
                entries.insert(relative.clone(), entry);
                collect_orphan_residue(
                    root,
                    &child,
                    &relative,
                    proof,
                    tracked_files,
                    budget,
                    entries,
                )?;
            }
            OrphanResidueKind::Special => {
                return Err(format!(
                    "special path {relative} remains; preserved it for inspection"
                ));
            }
            OrphanResidueKind::RegularFile if relative == ".git" => {
                let bytes = read_bounded_regular_file_at(
                    root,
                    directory.as_raw_fd(),
                    &name_c,
                    metadata,
                    WORKTREE_OWNERSHIP_WITNESS_MAX_BYTES,
                )?;
                if (metadata.device, metadata.inode)
                    != (proof.git_pointer_device, proof.git_pointer_inode)
                    || !git_pointer_matches_proof(&bytes, proof)
                {
                    return Err(
                        "the remaining .git pointer no longer matches the cleanup proof".into(),
                    );
                }
                entry.pointer_sha256 = Some(format!("{:x}", sha2::Sha256::digest(&bytes)));
                entries.insert(relative, entry);
            }
            OrphanResidueKind::RegularFile | OrphanResidueKind::Symlink => {
                if let Some(tracked) = tracked_files.get(&relative) {
                    let expected_symlink = tracked.mode == "120000";
                    if (kind == OrphanResidueKind::Symlink) != expected_symlink {
                        return Err(format!(
                            "tracked path {relative} changed type; preserved it for inspection"
                        ));
                    }
                    let actual = if expected_symlink {
                        hash_symlink_at(
                            root,
                            directory.as_raw_fd(),
                            &name_c,
                            metadata,
                            tracked.object_id.len(),
                        )?
                    } else {
                        let expected_executable = tracked.mode == "100755";
                        let actual_executable = metadata.mode & 0o111 != 0;
                        if expected_executable != actual_executable {
                            return Err(format!(
                                "tracked path {relative} changed executable mode; preserved it for inspection"
                            ));
                        }
                        entry.tracked_executable = Some(expected_executable);
                        hash_regular_file_at(
                            root,
                            directory.as_raw_fd(),
                            &name_c,
                            metadata,
                            tracked.object_id.len(),
                            budget.deadline,
                        )?
                    };
                    if actual != tracked.object_id {
                        return Err(format!(
                            "tracked path {relative} changed after cleanup was authorized; preserved it for inspection"
                        ));
                    }
                    entry.tracked_object_id = Some(tracked.object_id.clone());
                } else if under_ignored_prefix {
                    if kind == OrphanResidueKind::RegularFile {
                        verify_regular_file_mount(root, directory.as_raw_fd(), &name_c, metadata)?;
                    }
                } else {
                    return Err(format!(
                        "unverified path {relative} remains; preserved it for inspection"
                    ));
                }
                entries.insert(relative, entry);
            }
        }
    }
    Ok(())
}
