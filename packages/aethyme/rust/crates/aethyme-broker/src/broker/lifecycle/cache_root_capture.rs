//! Capturing and re-validating an initialized preparation cache root.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn preparation_cache_journal_has_rows(
    resource_db: &Path,
    root: &Path,
) -> std::io::Result<bool> {
    crate::preparation::rotation_journal::has_rows_at_or_below_root(resource_db, root)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn preparation_cache_journal_has_rows(
    _resource_db: &Path,
    _root: &Path,
) -> std::io::Result<bool> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "preparation-cache journal inspection is unsupported on this platform",
    ))
}

pub(super) fn capture_preparation_cache_root(
    path: &Path,
) -> Result<
    (
        PathBuf,
        Vec<u8>,
        crate::broker::PreparationCacheRootState,
        std::sync::Arc<File>,
    ),
    String,
> {
    if !path.is_absolute() || path.to_str().is_none() {
        return Err("preparation-cache root override must be an absolute UTF-8 path".into());
    }
    let canonical = std::fs::canonicalize(path).map_err(|error| {
        format!(
            "cannot canonicalize preparation-cache root {}: {error}",
            path.display()
        )
    })?;
    if canonical != path {
        return Err("preparation-cache root override must already be canonical".into());
    }
    let capture = crate::preparation::rotation_debt::capture_preparation_cache_root(path).map_err(
        |error| {
            format!(
                "cannot capture preparation-cache root {}: {error}",
                path.display()
            )
        },
    )?;
    let state = match capture.state {
        crate::preparation::rotation_debt::PreparationCacheRootCaptureState::Uninitialized => {
            crate::broker::PreparationCacheRootState::Uninitialized
        }
        crate::preparation::rotation_debt::PreparationCacheRootCaptureState::Marked {
            coordinator_db_path,
            nonce,
            cache_root_identity,
        } => crate::broker::PreparationCacheRootState::Marked {
            coordinator_db_path,
            nonce,
            cache_root_identity,
        },
    };
    Ok((
        canonical,
        capture.identity,
        state,
        std::sync::Arc::new(capture.directory),
    ))
}

pub(super) fn validate_captured_preparation_cache_root(
    path: &Path,
    expected_identity: &[u8],
    expected_state: &crate::broker::PreparationCacheRootState,
    captured_resource_db_path: Option<&Path>,
    pinned_directory: &File,
) -> Result<(), BrokerOpError> {
    let state = crate::preparation::rotation_debt::recheck_preparation_cache_root(
        path,
        pinned_directory,
        expected_identity,
    )
    .map_err(|error| BrokerOpError::InvalidStorageContext {
        reason: format!(
            "cannot recheck captured preparation-cache root {}: {error}",
            path.display()
        )
        .into_boxed_str(),
    })?;
    if !matches_capture_state(expected_state, &state) {
        return Err(BrokerOpError::InvalidStorageContext {
            reason: format!(
                "captured preparation-cache root {} has changed marker or namespace state",
                path.display()
            )
            .into_boxed_str(),
        });
    }
    if let crate::broker::PreparationCacheRootState::Marked {
        coordinator_db_path,
        ..
    } = expected_state
    {
        let captured_resource_db =
            captured_resource_db_path.ok_or_else(|| BrokerOpError::InvalidStorageContext {
                reason: "marked preparation-cache root has no captured host-resource database"
                    .into(),
            })?;
        let canonical = canonical_coordinator_db_path(captured_resource_db).map_err(|reason| {
            BrokerOpError::InvalidStorageContext {
                reason: reason.into_boxed_str(),
            }
        })?;
        if &canonical != coordinator_db_path {
            return Err(BrokerOpError::InvalidStorageContext {
                reason: "captured host-resource database differs from the preparation-cache root binding"
                    .into(),
            });
        }
    }
    Ok(())
}
