//! Writing a verified recovery archive.

use super::*;

// The explicit paths, timing bound, sync hook, and bundle writer are the
// narrow fault-injection seam used to verify the durable archive protocol.
#[allow(clippy::too_many_arguments)]
pub(super) fn write_verified_archive_with_bundle_writer<S, B>(
    repository: &GitRepo,
    checkout: &GitRepo,
    plan: &CleanupResolvePlan,
    task: Option<&str>,
    dir: &Path,
    bundle: &RecoveryBundleWriter<B>,
    sync_directory: &S,
    deadline: Option<Instant>,
) -> Result<(), String>
where
    S: Fn(&Path) -> std::io::Result<()>,
    B: Fn(&GitRepo, &[String], &[String], u64, Instant, &mut std::fs::File) -> Result<u64, String>,
{
    check_archive_deadline(deadline, "recovery archive write")?;
    let copy_span = crate::phase_telemetry::span("recovery_archive_apply_copy");
    require_real_directory(dir)?;
    let dir = dir
        .canonicalize()
        .map_err(|error| format!("cannot resolve archive staging directory: {error}"))?;
    require_real_directory(&dir)?;
    let (retirement_record_sha256, archive_created_at_ms, prerequisite_refs) =
        if is_retirement_archive_schema(plan.recovery_archive_schema_version) {
            let (record, bytes) = read_retirement_archive_record(&dir)?;
            let expected = retirement_archive_record_for_plan(plan, record.archive_created_at_ms)?;
            if record != expected {
                return Err("retirement staging record does not match the reviewed plan".into());
            }
            (
                Some(sha256_hex(&bytes)),
                record.archive_created_at_ms,
                record.prerequisite_refs,
            )
        } else {
            (None, now_ms(), None)
        };

    // Patches are taken again rather than trusted from the plan: the digest
    // check just passed, and a patch that no longer hashes the same means the
    // worktree moved in between.
    let mut patches = Vec::new();
    for (cached, file, expected) in [
        (true, STAGED_PATCH_FILE, &plan.staged_patch_sha256),
        (false, UNSTAGED_PATCH_FILE, &plan.unstaged_patch_sha256),
    ] {
        check_archive_deadline(deadline, "recovery patch capture")?;
        let bytes = checkout
            .recovery_patch(cached)
            .map_err(|error| format!("cannot take {file}: {error}"))?;
        let path = create_new_archive_file(&dir, file, &bytes)?;
        let written = describe_untracked_until(&path, file, deadline)
            .map_err(|error| format!("cannot safely read {file}: {error}"))?
            .ok_or_else(|| format!("{file} is not a regular file"))?;
        if written.bytes != bytes.len() as u64 || written.sha256 != *expected {
            return Err(format!("{file} no longer matches the reviewed plan"));
        }
        patches.push((written.bytes != 0).then_some(path));
    }

    check_archive_deadline(deadline, "recovery bundle preparation")?;
    let bundle_integrity = if !recovery_bundle_required(plan) {
        None
    } else {
        let bundle_deadline = recovery_bundle_deadline()?;
        let bundle_deadline =
            deadline.map_or(bundle_deadline, |operation| operation.min(bundle_deadline));
        let (path, mut bundle_file) = create_new_archive_file_handle(&dir, BUNDLE_FILE)?;
        let additional_roots = recovery_bundle_refs(plan);
        let streamed_bytes = match (bundle.write_to)(
            checkout,
            &plan.delivery_targets,
            &additional_roots,
            bundle.max_bytes,
            bundle_deadline,
            &mut bundle_file,
        ) {
            Ok(bytes) => bytes,
            Err(reason) => {
                if let Err(sync_error) = bundle_file.sync_all() {
                    return Err(format!(
                        "{reason}; cannot sync partial {BUNDLE_FILE}: {sync_error}"
                    ));
                }
                return Err(reason);
            }
        };
        bundle_file
            .sync_all()
            .map_err(|error| format!("cannot sync {BUNDLE_FILE}: {error}"))?;
        drop(bundle_file);
        let (bytes, sha256) = hash_regular_file_no_follow_until(&path, bundle.max_bytes, deadline)
            .map_err(|error| format!("cannot read back {BUNDLE_FILE}: {error}"))?;
        if bytes != streamed_bytes {
            return Err(format!("{BUNDLE_FILE} byte count changed after streaming"));
        }
        Some(RecoveryBundleIntegrity { bytes, sha256 })
    };
    let bundle = bundle_integrity.as_ref().map(|_| BUNDLE_FILE);

    let scratch = tempfile::tempdir().map_err(|error| format!("no scratch index: {error}"))?;
    repository
        .check_recovery_patches(
            &plan.head,
            patches[0].as_deref(),
            patches[1].as_deref(),
            &scratch.path().join("index"),
        )
        .map_err(|error| format!("the patches do not apply to {}: {error}", plan.head))?;

    let worktree = Path::new(&plan.worktree_path);
    let untracked_root = create_exclusive_archive_directory(&dir, UNTRACKED_DIRECTORY)?;
    for file in &plan.untracked_files {
        check_archive_deadline(deadline, "untracked recovery copy")?;
        if !is_contained_relative(&file.path) {
            return Err(format!(
                "untracked archive path is invalid: {:?}",
                file.path
            ));
        }
        let source = worktree.join(&file.path);
        let relative_path = Path::new(&file.path);
        let parent = relative_path.parent().unwrap_or_else(|| Path::new(""));
        let parent = ensure_archive_directory(&untracked_root, parent)?;
        let target =
            parent.join(relative_path.file_name().ok_or_else(|| {
                format!("untracked archive path has no filename: {:?}", file.path)
            })?);
        if file.symlink {
            let link = std::fs::read_link(&source)
                .map_err(|error| format!("cannot read link {}: {error}", file.path))?;
            std::os::unix::fs::symlink(link, &target)
                .map_err(|error| format!("cannot preserve link {}: {error}", file.path))?;
        } else {
            copy_regular_archive_file_until(&source, &untracked_root, &file.path, file, deadline)?;
        }
        let archived = describe_untracked_until(&target, &file.path, deadline)
            .map_err(|error| format!("cannot read back {}: {error}", file.path))?;
        if archived.as_ref() != Some(file) {
            return Err(format!(
                "{} changed while it was archived, or did not copy intact",
                file.path
            ));
        }
    }

    let ignored_root = create_exclusive_archive_directory(&dir, IGNORED_DIRECTORY)?;
    for file in &plan.ignored_files {
        check_archive_deadline(deadline, "ignored recovery copy")?;
        if !is_contained_relative(&file.path) {
            return Err(format!("ignored archive path is invalid: {:?}", file.path));
        }
        let source = worktree.join(&file.path);
        let relative_path = Path::new(&file.path);
        let parent = relative_path.parent().unwrap_or_else(|| Path::new(""));
        let parent = ensure_archive_directory(&ignored_root, parent)?;
        let target = parent.join(
            relative_path
                .file_name()
                .ok_or_else(|| format!("ignored archive path has no filename: {:?}", file.path))?,
        );
        if file.symlink {
            let link = std::fs::read_link(&source)
                .map_err(|error| format!("cannot read ignored link {}: {error}", file.path))?;
            std::os::unix::fs::symlink(link, &target)
                .map_err(|error| format!("cannot preserve ignored link {}: {error}", file.path))?;
        } else {
            copy_regular_archive_file_until(&source, &ignored_root, &file.path, file, deadline)?;
        }
        let archived = describe_untracked_until(&target, &file.path, deadline)
            .map_err(|error| format!("cannot read back ignored {}: {error}", file.path))?;
        if archived.as_ref() != Some(file) {
            return Err(format!(
                "ignored {} changed while it was archived, or did not copy intact",
                file.path
            ));
        }
    }

    check_archive_deadline(deadline, "recovery manifest write")?;
    let manifest_root_proofs_sha256 =
        if is_retirement_archive_schema(plan.recovery_archive_schema_version) {
            Some(recovery_root_proofs_sha256(&plan.recovery_root_proofs)?)
        } else {
            None
        };
    let manifest_delivery_targets_sha256 =
        if is_retirement_archive_schema(plan.recovery_archive_schema_version) {
            Some(delivery_targets_sha256(&plan.delivery_targets)?)
        } else {
            None
        };
    let manifest = RecoveryManifest {
        schema_version: plan.recovery_archive_schema_version,
        plan_digest: &plan.digest,
        created_at_ms: archive_created_at_ms,
        minimum_archive_retention_ms: if is_retirement_archive_schema(
            plan.recovery_archive_schema_version,
        ) {
            plan.minimum_archive_retention_ms
        } else {
            None
        },
        retirement_record_sha256: retirement_record_sha256.as_deref(),
        aethyme_version: env!("CARGO_PKG_VERSION"),
        repository: repository.root().to_string_lossy().into_owned(),
        session_id: plan.session_id,
        task,
        worktree_path: &plan.worktree_path,
        branch_ref: &plan.branch_ref,
        branch_tip: plan.branch_tip.as_deref(),
        checkout_branch_ref: is_retirement_archive_schema(plan.recovery_archive_schema_version)
            .then_some(plan.checkout_branch_ref.as_deref())
            .flatten(),
        checkout_branch_tip: is_retirement_archive_schema(plan.recovery_archive_schema_version)
            .then_some(plan.checkout_branch_tip.as_deref())
            .flatten(),
        recovery_root_proofs_sha256: manifest_root_proofs_sha256.as_deref(),
        recovery_root_proofs: is_retirement_archive_schema(plan.recovery_archive_schema_version)
            .then_some(plan.recovery_root_proofs.as_slice()),
        delivery_targets_sha256: manifest_delivery_targets_sha256.as_deref(),
        prerequisite_refs: (plan.recovery_archive_schema_version
            == PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION)
            .then_some(prerequisite_refs.as_deref())
            .flatten(),
        disposition: plan.disposition.as_str(),
        head: &plan.head,
        base: repository
            .head_commit()
            .ok()
            .and_then(|primary| crate::landing_base(repository, &plan.head, &primary).ok()),
        delivery_targets: &plan.delivery_targets,
        landing: &plan.landing,
        bundle,
        bundle_bytes: bundle_integrity.as_ref().map(|integrity| integrity.bytes),
        bundle_sha256: bundle_integrity
            .as_ref()
            .map(|integrity| integrity.sha256.as_str()),
        unlanded_commits: &plan.unlanded_commits,
        staged_patch: PatchRecord {
            file: STAGED_PATCH_FILE,
            bytes: plan.staged_patch_bytes,
            sha256: &plan.staged_patch_sha256,
        },
        unstaged_patch: PatchRecord {
            file: UNSTAGED_PATCH_FILE,
            bytes: plan.unstaged_patch_bytes,
            sha256: &plan.unstaged_patch_sha256,
        },
        untracked_directory: UNTRACKED_DIRECTORY,
        untracked_files: &plan.untracked_files,
        ignored_directory: IGNORED_DIRECTORY,
        ignored_paths: &plan.ignored_paths,
        ignored_files: &plan.ignored_files,
        ignored_policy_sha256: &plan.ignored_policy_sha256,
    };
    let manifest = serialize_recovery_manifest(&manifest, MAX_RECOVERY_MANIFEST_BYTES as usize)?;
    create_new_archive_file(&dir, MANIFEST_FILE, &manifest)?;
    let readme = restore_readme(plan, bundle.is_some());
    if readme.len() as u64 > MAX_RECOVERY_README_BYTES {
        return Err(format!(
            "restore README exceeds the {MAX_RECOVERY_README_BYTES}-byte archive size bound"
        ));
    }
    create_new_archive_file(&dir, README_FILE, readme.as_bytes())?;
    drop(copy_span);
    {
        let _span = crate::phase_telemetry::span("recovery_archive_apply_read_back");
        verify_recovery_archive_payload_for_plan(repository, &dir, plan)?;
    }
    check_archive_deadline(deadline, "recovery archive durability sync")?;
    sync_archive_directories_bottom_up_until(&dir, sync_directory, deadline)?;
    Ok(())
}
