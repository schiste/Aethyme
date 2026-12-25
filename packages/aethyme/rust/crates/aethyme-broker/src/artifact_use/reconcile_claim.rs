//! Holding the locks of one reconciliation and planning under them.

use super::*;

impl ArtifactUseReconcileClaim {
    pub(super) fn acquire(primary_root: &Path, checkout_root: &Path) -> io::Result<Self> {
        if !cfg!(unix) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "artifact-use marker reconciliation is unavailable on this platform",
            ));
        }
        let locations = resolve_existing_locations(primary_root, checkout_root)?;
        let layout_lock_file = open_existing_lock_readwrite(&locations.layout_lock_path)?;
        let layout_lock = super::super::ExclusiveFileLock::try_acquire(layout_lock_file)?
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::WouldBlock, "artifact-use layout is busy")
            })?;
        super::super::verify_named_lock_file(&locations.layout_lock_path, &layout_lock.file)?;
        locations.require_existing_unchanged()?;

        let checkout_lock_file = open_existing_lock_readwrite(&locations.lock_path)?;
        let checkout_lock = super::super::ExclusiveFileLock::try_acquire(checkout_lock_file)?
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::WouldBlock, "artifact-use checkout is busy")
            })?;
        super::super::verify_named_lock_file(&locations.lock_path, &checkout_lock.file)?;
        locations.require_existing_unchanged()?;

        let (marker_directory_identity, _) = read_reconcile_marker_inventory(&locations)?;
        Ok(Self {
            locations,
            marker_directory_identity,
            layout_lock_file: layout_lock.file.try_clone()?,
            checkout_lock_file: checkout_lock.file.try_clone()?,
            _layout_lock: layout_lock,
            _checkout_lock: checkout_lock,
        })
    }

    pub(super) fn plan(
        &self,
        selected_session_id: i64,
        cohort: &crate::auto_cleanup::ClosedArtifactCheckoutCohort,
        registry: &crate::worktree_registry::ArtifactUsePrimaryRootWitnessGuard,
    ) -> io::Result<(ArtifactUseReconcilePlan, Vec<ReconcileMarkerRecord>)> {
        self.locations.require_existing_unchanged()?;
        if cohort.worktree() != self.locations.checkout_root.as_path()
            || !cohort.session_ids().contains(&selected_session_id)
        {
            return Err(invalid_marker(
                "selected session is not in the exact closed checkout cohort",
            ));
        }
        if !registry.matches_marker_identity(
            &self.locations.primary_root,
            self.locations.primary_identity.device,
            self.locations.primary_identity.inode,
        ) {
            return Err(invalid_marker(
                "validated root registry witness does not bind the current primary root",
            ));
        }
        registry.revalidate()?;
        let (marker_directory_identity, records) =
            read_reconcile_marker_inventory(&self.locations)?;
        if marker_directory_identity != self.marker_directory_identity {
            return Err(invalid_marker(
                "artifact-use marker directory changed during reconciliation",
            ));
        }
        let mut markers = records
            .iter()
            .map(|record| ArtifactUseReconcileMarker {
                filename: record.filename.clone(),
                session_id: record.marker.session_id,
                invocation_id: record.marker.invocation_id.clone(),
                bytes_sha256: record.bytes_sha256.clone(),
                file_device: record.file_identity.device,
                file_inode: record.file_identity.inode,
                disposition: reconciliation_disposition(
                    &self.locations,
                    selected_session_id,
                    cohort,
                    registry,
                    record,
                ),
            })
            .collect::<Vec<_>>();
        markers.sort_by(|left, right| left.filename.cmp(&right.filename));
        let mut plan = ArtifactUseReconcilePlan {
            schema_version: 1,
            selected_session_id,
            cohort: cohort.clone(),
            primary_root: self.locations.primary_root.clone(),
            checkout_root: self.locations.checkout_root.clone(),
            checkout_key: self.locations.checkout_key.clone(),
            primary_identity: self.locations.primary_identity.clone(),
            checkout_identity: self.locations.checkout_identity.clone(),
            marker_directory_identity: marker_directory_identity.clone(),
            registry_witness: registry.witness().clone(),
            markers,
            digest: String::new(),
        };
        let serialized = serde_json::to_vec(&plan)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        plan.digest = format!("{:x}", Sha256::digest(serialized));
        Ok((plan, records))
    }

    pub(super) fn verify_inventory(&self, expected: &[ReconcileMarkerRecord]) -> io::Result<()> {
        self.locations.require_existing_unchanged()?;
        let (directory_identity, current) = read_reconcile_marker_inventory(&self.locations)?;
        if directory_identity != self.marker_directory_identity || current != expected {
            return Err(invalid_marker(
                "artifact-use marker inventory changed during apply",
            ));
        }
        Ok(())
    }
}

pub(super) fn resolve_existing_locations(
    primary_root: &Path,
    checkout_root: &Path,
) -> io::Result<ArtifactUseLocations> {
    let primary_root = primary_root.canonicalize()?;
    let checkout_root = checkout_root.canonicalize()?;
    let primary_identity = directory_identity(&primary_root)?;
    let primary_volume_uuid = capture_stable_volume_uuid(&primary_root, &primary_identity);
    let checkout_identity = directory_identity(&checkout_root)?;
    let checkout_volume_uuid = capture_stable_volume_uuid(&checkout_root, &checkout_identity);
    let checkout_key = checkout_key(&checkout_root)?;
    let state_dir = primary_root.join(".aethyme");
    let run_dir = state_dir.join("run");
    let runtime_dir = run_dir.join("artifact-use");
    for (path, label) in [
        (&state_dir, "repository state"),
        (&run_dir, "repository runtime"),
        (&runtime_dir, "artifact-use runtime"),
    ] {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.file_type().is_dir() {
            return Err(invalid_marker(format!(
                "{label} is not an existing real directory: {}",
                path.display()
            )));
        }
        if path.canonicalize()? != *path {
            return Err(invalid_marker(format!(
                "{label} path changed or contains a symlink: {}",
                path.display()
            )));
        }
    }
    let marker_dir = runtime_dir.join(format!("{checkout_key}.markers"));
    let marker_metadata = fs::symlink_metadata(&marker_dir)?;
    if !marker_metadata.file_type().is_dir()
        || marker_dir.canonicalize()? != marker_dir
        || !marker_dir.starts_with(&runtime_dir)
    {
        return Err(invalid_marker(
            "artifact-use marker path is not an existing real child of the runtime directory",
        ));
    }
    Ok(ArtifactUseLocations {
        primary_root,
        primary_identity,
        primary_volume_uuid,
        checkout_root,
        checkout_identity,
        checkout_volume_uuid,
        runtime_dir: runtime_dir.clone(),
        layout_lock_path: runtime_dir.join(format!("{checkout_key}.init.lock")),
        lock_path: runtime_dir.join(format!("{checkout_key}.lock")),
        marker_dir,
        checkout_key,
    })
}
