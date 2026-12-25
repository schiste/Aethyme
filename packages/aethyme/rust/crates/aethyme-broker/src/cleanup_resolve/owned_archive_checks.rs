//! Whether an archive is this repository's own and intact.

use super::*;

impl Broker {
    /// Prove `dir` is a complete recovery archive this repository's broker
    /// wrote, or say why not. Used both to propose an archive and, again, to
    /// remove one, so nothing is deleted on evidence checked only at review.
    pub(crate) fn owned_recovery_archive(
        &self,
        dir: &Path,
    ) -> Result<OwnedRecoveryArchive, String> {
        self.owned_recovery_archive_with(
            dir,
            &self.inspected_recovery_archive_roots(),
            ArchiveProof::Full { deadline: None },
        )
    }

    /// [`Self::owned_recovery_archive`] against archive roots inspected
    /// once by the caller (one inspection per run, not per archive), with
    /// the proof `proof` asks for. [`ArchiveProof::Metadata`] reads only
    /// the manifest and the session record: enough to list, size and
    /// classify, never enough to delete or restore on.
    pub(crate) fn owned_recovery_archive_with(
        &self,
        dir: &Path,
        roots: &[Result<PathBuf, String>],
        proof: ArchiveProof,
    ) -> Result<OwnedRecoveryArchive, String> {
        let root = archive_root_among(dir, roots)?;
        let metadata =
            std::fs::symlink_metadata(dir).map_err(|error| format!("cannot read: {error}"))?;
        if !metadata.is_dir() {
            return Err("not a directory".into());
        }
        if dir
            .extension()
            .is_some_and(|extension| extension == "partial")
        {
            return Err("an archive that was never completed".into());
        }
        if !dir.parent().is_some_and(|parent| same_path(parent, &root)) {
            return Err(format!("not directly under {}", root.display()));
        }
        let manifest_path = dir.join(MANIFEST_FILE);
        let bytes = read_recovery_manifest(&manifest_path)
            .map_err(|reason| format!("no broker manifest; {reason}"))?;
        let manifest: StoredManifest = serde_json::from_slice(&bytes)
            .map_err(|error| format!("unreadable manifest: {error}"))?;
        if !matches!(
            manifest.schema_version,
            LEGACY_RECOVERY_ARCHIVE_SCHEMA_VERSION
                | PREVIOUS_RECOVERY_ARCHIVE_SCHEMA_VERSION
                | PREVIOUS_BUNDLE_RECOVERY_ARCHIVE_SCHEMA_VERSION
                | RECOVERY_ARCHIVE_SCHEMA_VERSION
                | RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
                | PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
        ) {
            return Err(format!(
                "manifest schema {} is not supported",
                manifest.schema_version
            ));
        }
        validate_manifest_identity(&manifest)?;
        if manifest.schema_version == PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION {
            let retirement_digest = manifest
                .plan_digest
                .as_deref()
                .ok_or_else(|| "schema v6 archive is missing its plan digest".to_owned())?;
            let expected_name = pinned_retirement_archive_name(
                manifest.session_id,
                &manifest.head,
                retirement_digest,
            )?;
            if dir.file_name().and_then(std::ffi::OsStr::to_str) != Some(expected_name.as_str()) {
                return Err(format!(
                    "schema v6 archive directory name is not its canonical retirement identity: expected {expected_name}"
                ));
            }
        }
        // Ownership is decided from the manifest and the session record
        // first: an archive of another repository or an unknown session is
        // refused before any of its content is read.
        if !same_path(Path::new(&manifest.repository), self.main_root()) {
            return Err(format!(
                "manifest names another repository: {}",
                manifest.repository
            ));
        }
        let session = self
            .store_ref()
            .session(manifest.session_id)
            .map_err(|_| format!("session {} is not recorded here", manifest.session_id))?;
        let short = |branch: &str| branch.trim_start_matches("refs/heads/").to_owned();
        if short(&session.branch) != short(&manifest.branch_ref) {
            return Err(format!(
                "session {} ran on {}, not {}",
                manifest.session_id, session.branch, manifest.branch_ref
            ));
        }
        let deadline = match proof {
            ArchiveProof::Metadata => None,
            ArchiveProof::Full { deadline } => {
                FULL_ARCHIVE_VERIFICATIONS.with(|count| count.set(count.get() + 1));
                verify_recovery_archive_tree_until(dir, &manifest, deadline)?;
                if is_retirement_archive_schema(manifest.schema_version) {
                    verify_retirement_archive_record_for_manifest(dir, &manifest)?;
                }
                Some(deadline)
            }
        };
        let bundle_deadline = |deadline: Option<Instant>| {
            recovery_bundle_deadline().map(|bundle| deadline.map_or(bundle, |d| d.min(bundle)))
        };
        if let Some(deadline) = deadline
            && manifest.schema_version == RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
        {
            let proofs = manifest.recovery_root_proofs.as_deref().ok_or_else(|| {
                "schema v5 archive is missing its recovery root proofs".to_owned()
            })?;
            validate_available_root_proofs_from_delivery(
                self.repo_handle(),
                &manifest.delivery_targets,
                proofs,
            )?;
            let bundled_roots = recovery_bundle_roots_from_manifest(&manifest)?;
            if !bundled_roots.is_empty() {
                verify_recovery_bundle(
                    self.repo_handle(),
                    &dir.join(BUNDLE_FILE),
                    &bundled_roots,
                    bundle_deadline(deadline)?,
                )?;
            }
        } else if let Some(deadline) = deadline
            && manifest.schema_version == PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
        {
            let proofs = manifest.recovery_root_proofs.as_deref().ok_or_else(|| {
                "schema v6 archive is missing its recovery root proofs".to_owned()
            })?;
            validate_available_root_proofs_from_delivery(
                self.repo_handle(),
                &manifest.delivery_targets,
                proofs,
            )?;
            let bundled_roots = recovery_bundle_roots_from_manifest(&manifest)?;
            if !bundled_roots.is_empty() {
                verify_recovery_bundle(
                    self.repo_handle(),
                    &dir.join(BUNDLE_FILE),
                    &bundled_roots,
                    bundle_deadline(deadline)?,
                )?;
            }
            let prerequisite_refs = manifest
                .prerequisite_refs
                .as_deref()
                .ok_or_else(|| "schema v6 archive is missing its prerequisite refs".to_owned())?;
            verify_recovery_prerequisite_refs_installed(
                self.repo_handle(),
                prerequisite_refs,
                bundle_deadline(deadline)?,
            )?;
        }
        let recovery_roots = if is_retirement_archive_schema(manifest.schema_version) {
            manifest
                .recovery_root_proofs
                .clone()
                .ok_or_else(|| "schema v5 archive is missing its recovery root proofs".to_owned())?
        } else {
            vec![RecoveryRootProof {
                ref_name: "HEAD".into(),
                object_id: manifest.head.clone(),
                available_from_delivery: !manifest.unlanded_commits.contains(&manifest.head),
            }]
        };
        Ok(OwnedRecoveryArchive {
            path: dir.to_path_buf(),
            session_id: manifest.session_id,
            head: manifest.head,
            recovery_roots,
            created_at_ms: manifest.created_at_ms,
            minimum_archive_retention_ms: manifest.minimum_archive_retention_ms,
            prerequisite_refs: manifest.prerequisite_refs.clone().unwrap_or_default(),
            retirement_digest: (manifest.schema_version
                == PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION)
                .then(|| manifest.plan_digest.clone())
                .flatten(),
            prerequisite_targets: if manifest.schema_version
                == PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
            {
                manifest.delivery_targets.clone()
            } else {
                Vec::new()
            },
            holds_uncommitted: holds_uncommitted_content(
                manifest.staged_patch.bytes,
                manifest.unstaged_patch.bytes,
                &manifest.untracked_files,
                manifest.ignored_files.as_deref(),
            ),
        })
    }
}
