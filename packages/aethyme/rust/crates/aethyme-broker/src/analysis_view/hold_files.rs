//! Writing a hold atomically.

use super::*;

pub(super) fn ensure_holds_dir(view_dir: &Path) -> Result<PathBuf, ViewError> {
    let dir = holds_dir(view_dir);
    match std::fs::symlink_metadata(&dir) {
        Ok(metadata) if metadata.file_type().is_dir() => Ok(dir),
        Ok(_) => Err(ViewError::Corrupt {
            view: view_dir.display().to_string(),
            detail: "holds path is not a real directory".into(),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(&dir).map_err(io(&dir))?;
            Ok(dir)
        }
        Err(source) => Err(ViewError::Io { path: dir, source }),
    }
}

pub(super) fn create_hold_temporary(dir: &Path) -> Result<(PathBuf, File), ViewError> {
    for _ in 0..1024 {
        let sequence = HOLD_TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(".hold-{}-{sequence}.tmp", std::process::id()));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(source) => return Err(ViewError::Io { path, source }),
        }
    }
    Err(ViewError::Io {
        path: dir.to_path_buf(),
        source: std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "could not allocate a unique hold temporary file",
        ),
    })
}

impl Drop for HoldTemporary {
    fn drop(&mut self) {
        match std::fs::remove_file(&self.0) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => crate::warn_unrecorded(
                &format!("remove temporary view hold {}", self.0.display()),
                Err::<(), _>(error),
            ),
        }
    }
}

pub(super) fn write_hold_atomic(dir: &Path, path: &Path, body: &[u8]) -> Result<(), ViewError> {
    let (temporary, mut file) = create_hold_temporary(dir)?;
    let _cleanup = HoldTemporary(temporary.clone());
    file.write_all(body).map_err(io(&temporary))?;
    file.sync_all().map_err(io(&temporary))?;
    drop(file);
    std::fs::rename(&temporary, path).map_err(io(path))?;
    sync_dir(dir)
}
