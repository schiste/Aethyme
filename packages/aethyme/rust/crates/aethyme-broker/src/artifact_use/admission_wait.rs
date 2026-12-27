//! Admission with a bounded wait for the layout lock.

use super::*;

pub(super) fn begin_artifact_use_with_layout_wait(
    primary_root: &Path,
    checkout_root: &Path,
    session_id: i64,
    invocation_id: &str,
    layout_wait: Duration,
) -> io::Result<ArtifactUseAdmission> {
    if session_id < 0 || invocation_id.is_empty() || invocation_id.len() > 256 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "artifact-use admission requires a nonnegative session ID and a bounded invocation ID",
        ));
    }
    if !cfg!(unix) {
        return Ok(ArtifactUseAdmission::ProtocolUnavailable);
    }
    let locations = ArtifactUseLocations::resolve(primary_root, checkout_root)?;
    let lock = locations.acquire_shared_checkout_lock(layout_wait)?;
    locations.require_unchanged()?;

    let nonce = next_nonce();
    let marker_path = locations.marker_dir.join(format!("{nonce}.json"));
    let (schema_version, primary_volume_uuid, checkout_volume_uuid) =
        locations.new_marker_volume_evidence();
    let marker = ArtifactUseMarker {
        schema_version,
        nonce,
        primary_root: path_text(&locations.primary_root)?,
        primary_device: locations.primary_identity.device,
        primary_inode: locations.primary_identity.inode,
        primary_volume_uuid,
        checkout_root: path_text(&locations.checkout_root)?,
        checkout_device: locations.checkout_identity.device,
        checkout_inode: locations.checkout_identity.inode,
        checkout_volume_uuid,
        checkout_key: locations.checkout_key.clone(),
        session_id,
        invocation_id: invocation_id.to_owned(),
        phase: ArtifactUsePhase::PreDispatch,
        process: None,
    };
    locations.marker_for(&marker)?;
    let marker_file = create_marker_file(&marker_path)?;
    if let Err(error) = write_new_marker(&marker_path, &marker_file, &marker, &locations.marker_dir)
    {
        // No command has been dispatched yet, so removal is safe. If cleanup
        // or its directory sync fails, the remaining marker is conservatively
        // retained for future reconciliation.
        let cleanup = remove_new_marker(&marker_path, &marker_file, &locations.marker_dir);
        return match cleanup {
            Ok(()) => Err(error),
            Err(cleanup_error) => Err(io::Error::new(
                error.kind(),
                format!("{error}; pre-dispatch marker cleanup also failed: {cleanup_error}"),
            )),
        };
    }
    if let Err(error) = locations.require_unchanged() {
        let cleanup = remove_new_marker(&marker_path, &marker_file, &locations.marker_dir);
        return match cleanup {
            Ok(()) => Err(error),
            Err(cleanup_error) => Err(io::Error::new(
                error.kind(),
                format!("{error}; pre-dispatch marker cleanup also failed: {cleanup_error}"),
            )),
        };
    }
    Ok(ArtifactUseAdmission::Admitted(Box::new(
        ArtifactUseProducer {
            _lock: lock,
            marker_file,
            marker_path,
            marker,
            marker_removed: false,
            locations,
        },
    )))
}
