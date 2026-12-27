//! The client side of the daemon socket.

use super::*;

impl RuntimeBundlePin {
    /// Take the pin file mapped to stdin by the daemon launcher. The marker
    /// alone does not establish the pin: the descriptor's inode, exact path,
    /// executable bundle, and full router/engine identity are all checked.
    /// The child closes the pin on any later exec while retaining it for the
    /// daemon's lifetime.
    pub fn take_inherited_from_environment() -> Result<Option<Self>, String> {
        let Some(pin) = take_inherited_pin_file_from_stdin()? else {
            return Ok(None);
        };
        let executable = std::env::current_exe().map_err(|error| error.to_string())?;
        let executable = fs::canonicalize(&executable).map_err(|error| error.to_string())?;
        let expected_engine = pin.engine_path();
        if executable != expected_engine {
            return Err("inherited runtime pin does not name the running engine bundle".into());
        }
        let mut budget =
            RuntimeValidationBudget::new(Duration::from_secs(8), MAX_RUNTIME_BINARY_BYTES * 2);
        if validate_runtime_bundle_pair(
            &pin.managed_root,
            &pin.bundle_name,
            &runtime_build_identity(),
            &mut budget,
        )?
        .is_none()
        {
            return Err(
                "inherited runtime pin bundle does not match the running engine build".into(),
            );
        }
        Ok(Some(pin))
    }

    /// Remove a stale pin file while holding its exclusive lock and the
    /// installation's exclusive update lock. Keeping the lock file only while
    /// a bundle exists bounds the pin inventory over repeated updates.
    pub fn remove_pin_file(&self) -> std::io::Result<()> {
        use std::os::unix::fs::MetadataExt;

        let named = fs::symlink_metadata(&self.path)?;
        let opened = self.file.metadata()?;
        if !named.is_file()
            || named.dev() != opened.dev()
            || named.ino() != opened.ino()
            || opened.nlink() != 1
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "runtime pin path changed before removal",
            ));
        }
        fs::remove_file(&self.path)
    }
}

pub(super) fn take_inherited_pin_file_from_stdin() -> Result<Option<RuntimeBundlePin>, String> {
    let marker = std::env::var_os(RUNTIME_PIN_STDIN_ENV);
    let path_value = std::env::var_os(RUNTIME_PIN_PATH_ENV);
    if marker.is_none() && path_value.is_none() {
        return Ok(None);
    }
    if marker.as_deref() != Some(std::ffi::OsStr::new("1")) {
        return Err("inherited runtime pin marker is invalid".into());
    }
    let path_value = path_value.ok_or("inherited runtime pin path is missing")?;
    // SAFETY: the launcher maps the verified pin file to stdin only when
    // it sets the marker above. Taking ownership closes fd 0 when the
    // retained pin is dropped; daemon serve never reads stdin.
    if unsafe { libc::fcntl(0, libc::F_GETFD) } < 0 {
        return Err("inherited runtime pin stdin is not open".into());
    }
    let path = PathBuf::from(path_value);
    // SAFETY: fd 0 is the descriptor supplied by start_detached_with_runtime_pin and the
    // pin guard becomes its sole Rust owner in this child.
    let file = unsafe { File::from_raw_fd(0) };
    set_close_on_exec(file.as_raw_fd(), true).map_err(|error| error.to_string())?;
    let pin = validate_open_runtime_pin_file(file, &path)
        .map_err(|error| format!("validate inherited runtime pin: {error}"))?;
    Ok(Some(pin))
}
