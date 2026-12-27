//! Initializing the cache root.

use super::*;

pub(crate) fn initialize_preparation_cache_root(
    path: &Path,
    expected_root_identity: &[u8],
    pinned_directory: &File,
    coordinator_db_path: &Path,
    journal_has_rows_under_root: impl Fn() -> io::Result<bool>,
) -> io::Result<InitializedPreparationCacheRoot> {
    let deadline = Instant::now() + PREPARATION_ROOT_LOCK_WAIT;
    let expected_identity = decode_directory_identity(expected_root_identity)?;
    let pinned_identity = identity_for_directory(pinned_directory)?;
    if !pinned_identity.same_directory(&expected_identity) {
        return Err(invalid_record(
            "pinned preparation-cache root identity changed before initialization",
        ));
    }
    validate_coordinator_db_path(coordinator_db_path)?;
    ensure_cache_root_path_identity(path, pinned_directory, &expected_identity, deadline)?;
    let lock_name = component(PREPARATION_ROOT_LOCK)?;
    let lock = open_or_create_preparation_root_lock(pinned_directory, &lock_name)?;
    acquire_preparation_root_lock(&lock, deadline)?;
    ensure_component_identity(
        pinned_directory.as_raw_fd(),
        &lock_name,
        file_identity(&lock)?,
    )?;
    ensure_cache_root_path_identity(path, pinned_directory, &expected_identity, deadline)?;

    let marker_name = component(PREPARATION_ROOT_MARKER)?;
    let (marker, marker_before) = match read_component(pinned_directory.as_raw_fd(), &marker_name)?
    {
        Some(read) => {
            let marker =
                decode_preparation_cache_root_marker(&read.bytes, path, &expected_identity)?;
            if marker.coordinator_db_path != coordinator_db_path {
                return Err(invalid_record(
                    "preparation-cache root is bound to a different host-resource database path",
                ));
            }
            (marker, read)
        }
        None => {
            if !preparation_root_contains_only_names(
                pinned_directory,
                &[PREPARATION_ROOT_LOCK.as_bytes()],
                deadline,
            )? {
                return Err(invalid_record(
                    "uninitialized preparation-cache root contains unowned entries",
                ));
            }
            if journal_has_rows_under_root()? {
                return Err(invalid_record(
                    "uninitialized preparation-cache root has prior rotation journal state",
                ));
            }
            ensure_cache_root_path_identity(path, pinned_directory, &expected_identity, deadline)?;
            let marker = PreparationCacheRootMarker {
                schema: PREPARATION_ROOT_MARKER_SCHEMA.to_owned(),
                version: PREPARATION_ROOT_MARKER_VERSION,
                root_path: path.to_path_buf(),
                root_identity: expected_identity.clone(),
                coordinator_db_path: coordinator_db_path.to_path_buf(),
                nonce: random_nonce()?,
            };
            let bytes = serde_json::to_vec(&marker)
                .map_err(|error| invalid_record(&format!("cannot encode root marker: {error}")))?;
            if bytes.len() > MAX_RECORD_BYTES as usize {
                return Err(invalid_record("preparation-cache root marker is too large"));
            }
            let mut file = create_regular_exclusive(pinned_directory.as_raw_fd(), &marker_name)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            pinned_directory.sync_all()?;
            let read = read_component(pinned_directory.as_raw_fd(), &marker_name)?
                .ok_or_else(|| invalid_record("preparation-cache root marker disappeared"))?;
            if read.bytes != bytes {
                return Err(invalid_record(
                    "preparation-cache root marker changed after publication",
                ));
            }
            (marker, read)
        }
    };

    let child_name = preparation_cache_child_component(&marker.nonce)?;
    let child = match directory_identity_at(pinned_directory.as_raw_fd(), &child_name)? {
        Some(identity) => {
            let directory = open_directory_at(pinned_directory.as_raw_fd(), &child_name)?;
            let actual = identity_for_directory(&directory)?;
            if !actual.same_directory(&identity) {
                return Err(invalid_record(
                    "preparation-cache namespace changed while opening",
                ));
            }
            (directory, actual)
        }
        None => {
            if journal_has_rows_under_root()? {
                return Err(invalid_record(
                    "preparation-cache namespace is absent while rotation journal state remains",
                ));
            }
            let current_marker = read_component(pinned_directory.as_raw_fd(), &marker_name)?
                .ok_or_else(|| invalid_record("preparation-cache root marker disappeared"))?;
            if current_marker.identity != marker_before.identity
                || current_marker.bytes != marker_before.bytes
            {
                return Err(invalid_record(
                    "preparation-cache root marker changed before namespace creation",
                ));
            }
            if !preparation_root_contains_only_names(
                pinned_directory,
                &[
                    PREPARATION_ROOT_LOCK.as_bytes(),
                    PREPARATION_ROOT_MARKER.as_bytes(),
                    b".DS_Store",
                ],
                deadline,
            )? {
                return Err(invalid_record(
                    "preparation-cache root contains unknown entries before namespace creation",
                ));
            }
            ensure_cache_root_path_identity(path, pinned_directory, &expected_identity, deadline)?;
            // SAFETY: pinned_directory is a live directory descriptor and
            // child_name is a NUL-terminated single component.
            if unsafe {
                libc::mkdirat(
                    pinned_directory.as_raw_fd(),
                    child_name.as_ptr(),
                    0o700 as libc::mode_t,
                )
            } != 0
            {
                return Err(io::Error::last_os_error());
            }
            normalize_created_directory_mode(
                pinned_directory.as_raw_fd(),
                &child_name,
                0o700 as libc::mode_t,
            )?;
            pinned_directory.sync_all()?;
            let directory = open_directory_at(pinned_directory.as_raw_fd(), &child_name)?;
            let identity = identity_for_directory(&directory)?;
            (directory, identity)
        }
    };
    let child_identity = child.1.encode()?;
    if !preparation_root_contains_only_names(
        pinned_directory,
        &[
            PREPARATION_ROOT_LOCK.as_bytes(),
            PREPARATION_ROOT_MARKER.as_bytes(),
            child_name.to_bytes(),
            b".DS_Store",
        ],
        deadline,
    )? {
        return Err(invalid_record(
            "initialized preparation-cache root contains unknown entries",
        ));
    }
    let marker_after = read_component(pinned_directory.as_raw_fd(), &marker_name)?
        .ok_or_else(|| invalid_record("preparation-cache root marker disappeared"))?;
    let validated_after =
        decode_preparation_cache_root_marker(&marker_after.bytes, path, &expected_identity)?;
    if validated_after != marker || marker_before.identity != marker_after.identity {
        return Err(invalid_record(
            "preparation-cache root marker changed during initialization",
        ));
    }
    ensure_cache_root_path_identity(path, pinned_directory, &expected_identity, deadline)?;
    Ok(InitializedPreparationCacheRoot {
        nonce: marker.nonce,
        root_identity: expected_identity.encode()?,
        cache_root_identity: child_identity,
        coordinator_db_path: marker.coordinator_db_path,
    })
}

fn validate_coordinator_db_path(path: &Path) -> io::Result<()> {
    if !path.is_absolute()
        || path.parent().is_none()
        || path.file_name().is_none()
        || path.to_str().is_none()
        || path.as_os_str().as_bytes().len() > 4096
        || path.components().any(|component| {
            matches!(
                component,
                std::path::Component::CurDir | std::path::Component::ParentDir
            )
        })
    {
        return Err(invalid_record(
            "captured host-resource database path is not canonical and bounded",
        ));
    }
    Ok(())
}
