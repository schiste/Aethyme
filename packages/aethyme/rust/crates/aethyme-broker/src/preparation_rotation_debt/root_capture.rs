//! Capturing and rechecking the cache root.

use super::*;

/// Capture an existing, canonical directory without creating or repairing any
/// state. A missing marker is represented as Uninitialized; callers may
/// promote it only from an explicit writable open while holding the repository
/// preparation-cache lease.
pub(crate) fn capture_preparation_cache_root(
    path: &Path,
) -> io::Result<PreparationCacheRootCapture> {
    if !path.is_absolute()
        || path.parent().is_none()
        || path.to_str().is_none()
        || path.as_os_str().as_bytes().len() > 4096
    {
        return Err(invalid_record(
            "preparation-cache override must be a bounded absolute UTF-8 directory path",
        ));
    }
    let canonical = std::fs::canonicalize(path)?;
    if canonical != path {
        return Err(invalid_record(
            "preparation-cache override must already be canonical",
        ));
    }
    let deadline = Instant::now() + PREPARATION_ROOT_LOCK_WAIT;
    let directory = open_real_directory_chain(path, deadline)?;
    let identity = identity_for_directory(&directory)?;
    ensure_cache_root_path_identity(path, &directory, &identity, deadline)?;
    let identity_bytes = identity.encode()?;
    let state = read_preparation_cache_root_state(path, &directory, &identity, deadline)?;
    ensure_cache_root_path_identity(path, &directory, &identity, deadline)?;
    Ok(PreparationCacheRootCapture {
        directory,
        identity: identity_bytes,
        state,
    })
}

/// Re-read ownership and namespace state through the already pinned root.
/// Every call checks the path binding before and after reading current state;
/// neither marker contents nor successful validation are cached across mutations.
pub(crate) fn recheck_preparation_cache_root(
    path: &Path,
    pinned_directory: &File,
    expected_root_identity: &[u8],
) -> io::Result<PreparationCacheRootCaptureState> {
    let identity = decode_directory_identity(expected_root_identity)?;
    let deadline = Instant::now() + PREPARATION_ROOT_LOCK_WAIT;
    ensure_cache_root_path_identity(path, pinned_directory, &identity, deadline)?;
    let state = read_preparation_cache_root_state(path, pinned_directory, &identity, deadline)?;
    ensure_cache_root_path_identity(path, pinned_directory, &identity, deadline)?;
    Ok(state)
}

fn read_preparation_cache_root_state(
    path: &Path,
    directory: &File,
    identity: &DirectoryIdentity,
    deadline: Instant,
) -> io::Result<PreparationCacheRootCaptureState> {
    let lock_name = component(PREPARATION_ROOT_LOCK)?;
    let lock = read_component(directory.as_raw_fd(), &lock_name)?;
    if lock.as_ref().is_some_and(|lock| !lock.bytes.is_empty()) {
        return Err(invalid_record("preparation-cache root lock is not empty"));
    }

    let marker_name = component(PREPARATION_ROOT_MARKER)?;
    let marker_read = read_component(directory.as_raw_fd(), &marker_name)?;
    let state = match marker_read {
        None => {
            let mut allowed = Vec::new();
            if lock.is_some() {
                allowed.push(PREPARATION_ROOT_LOCK.as_bytes());
            }
            if !preparation_root_contains_only_names(directory, &allowed, deadline)? {
                return Err(invalid_record(
                    "uninitialized preparation-cache root contains unowned entries",
                ));
            }
            PreparationCacheRootCaptureState::Uninitialized
        }
        Some(marker) => {
            let parsed = decode_preparation_cache_root_marker(&marker.bytes, path, identity)?;
            if lock.is_none() {
                return Err(invalid_record(
                    "initialized preparation-cache root has no stable lock file",
                ));
            }
            let child_name = preparation_cache_child_component(&parsed.nonce)?;
            let child_identity = directory_identity_at(directory.as_raw_fd(), &child_name)?
                .map(|child| child.encode())
                .transpose()?;
            let mut allowed = vec![
                PREPARATION_ROOT_LOCK.as_bytes(),
                PREPARATION_ROOT_MARKER.as_bytes(),
            ];
            if child_identity.is_some() {
                allowed.push(child_name.to_bytes());
            }
            allowed.push(b".DS_Store");
            if !preparation_root_contains_only_names(directory, &allowed, deadline)? {
                return Err(invalid_record(
                    "initialized preparation-cache root contains unknown entries",
                ));
            }
            PreparationCacheRootCaptureState::Marked {
                coordinator_db_path: parsed.coordinator_db_path,
                nonce: parsed.nonce,
                cache_root_identity: child_identity,
            }
        }
    };
    Ok(state)
}

/// Create or open one private cache-root child beneath a pinned, owner-bound
/// worktree placement directory. Existing entries are opened without following
/// symlinks; their cache-root marker is validated by the caller before use.
pub(crate) fn ensure_preparation_cache_root_child(
    parent_path: &Path,
    child_name: &str,
    expected_parent_identity: &[u8],
) -> io::Result<()> {
    let expected_parent = decode_directory_identity(expected_parent_identity)?;
    let deadline = Instant::now() + PREPARATION_ROOT_LOCK_WAIT;
    let parent = open_real_directory_chain(parent_path, deadline)?;
    let parent_identity = identity_for_directory(&parent)?;
    if !parent_identity.same_directory(&expected_parent) {
        return Err(invalid_record(
            "worktree placement root changed before cache-root creation",
        ));
    }
    let child_name = component(child_name)?;
    let child = match open_directory_at(parent.as_raw_fd(), &child_name) {
        Ok(child) => child,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // SAFETY: parent is pinned and child_name is a validated single
            // component. mkdirat cannot follow or replace another entry.
            let created = if unsafe {
                libc::mkdirat(
                    parent.as_raw_fd(),
                    child_name.as_ptr(),
                    0o700 as libc::mode_t,
                )
            } == 0
            {
                true
            } else {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::AlreadyExists {
                    return Err(error);
                }
                false
            };
            if created {
                normalize_created_directory_mode(
                    parent.as_raw_fd(),
                    &child_name,
                    0o700 as libc::mode_t,
                )?;
                parent.sync_all()?;
            }
            open_directory_at(parent.as_raw_fd(), &child_name)?
        }
        Err(error) => return Err(error),
    };
    identity_for_directory(&child)?;
    ensure_cache_root_path_identity(parent_path, &parent, &expected_parent, deadline)
}
