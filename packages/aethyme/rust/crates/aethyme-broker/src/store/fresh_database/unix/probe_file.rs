//! A retained probe descriptor.

use super::*;

/// Opaque native token for a probe descriptor retained until SQLite's
/// Unix VFS can close it without releasing process-associated locks.
/// This guard is scoped to the initialized bundled SQLite runtime.
pub(super) struct SqliteProbeFile {
    pub(super) handle: NonZeroU64,
}

impl SqliteProbeFile {
    pub(super) fn open(
        path: &Path,
        kind: u32,
        label: &str,
    ) -> Result<(Self, ProbeMetadata), BrokerError> {
        Self::open_recording_code(path, kind, label, &mut None)
    }

    pub(super) fn open_recording_code(
        path: &Path,
        kind: u32,
        label: &str,
        failure_code: &mut Option<i32>,
    ) -> Result<(Self, ProbeMetadata), BrokerError> {
        let path_c = CString::new(path.as_os_str().as_bytes()).map_err(|source| {
            io_error(
                path,
                std::io::Error::new(std::io::ErrorKind::InvalidInput, source),
            )
        })?;
        let mut result = SqliteProbeResultV1::new();
        // SAFETY: path_c is NUL-terminated and remains alive through the
        // call; result is a writable repr(C) v1 object initialized above.
        let code = unsafe { sqlite3_aethyme_probe_acquire_v1(path_c.as_ptr(), kind, &mut result) };
        if code != rusqlite::ffi::SQLITE_OK {
            *failure_code = Some(code);
            return Err(sqlite_probe_error(path, label, code));
        }
        let Some(handle) = NonZeroU64::new(result.handle) else {
            return Err(refusal(format!(
                "{label} probe returned success without a descriptor token"
            )));
        };
        let file = Self { handle };
        if result.abi_version != SQLITE_PROBE_ABI_V1
            || result.struct_size as usize != std::mem::size_of::<SqliteProbeResultV1>()
        {
            return Err(refusal(format!(
                "{label} probe returned an invalid ABI record"
            )));
        }
        let metadata = result.metadata(path, label)?;
        Ok((file, metadata))
    }

    pub(super) fn metadata_snapshot(
        &self,
        path: &Path,
        label: &str,
    ) -> Result<ProbeMetadata, BrokerError> {
        let mut result = SqliteProbeResultV1::new();
        // SAFETY: result is a writable repr(C) v1 object; the token was
        // created by the matching native acquire function and is live.
        let code = unsafe { sqlite3_aethyme_probe_metadata_v1(self.handle.get(), &mut result) };
        if code != rusqlite::ffi::SQLITE_OK {
            return Err(sqlite_probe_error(path, label, code));
        }
        if result.abi_version != SQLITE_PROBE_ABI_V1
            || result.struct_size as usize != std::mem::size_of::<SqliteProbeResultV1>()
            || result.handle != 0
        {
            return Err(refusal(format!(
                "{label} probe returned an invalid metadata record"
            )));
        }
        result.metadata(path, label)
    }
}

impl Drop for SqliteProbeFile {
    fn drop(&mut self) {
        // SAFETY: this object owns the unique nonzero token returned by
        // acquire; SQLite's native helper serializes and validates release.
        let code = unsafe { sqlite3_aethyme_probe_release_v1(self.handle.get()) };
        if code != rusqlite::ffi::SQLITE_OK {
            crate::warn_unrecorded(
                "release SQLite metadata probe",
                Err::<(), String>(format!("native release returned SQLite code {code}")),
            );
        }
    }
}
