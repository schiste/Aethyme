//! Pinning the Mergiraf binary and building its command.

use super::*;

impl MergirafEngine {
    /// Verify the requested digest and version before admitting any inputs.
    /// Executing a private copy binds subsequent calls to the acquired bytes.
    pub fn pin(executable: &Path, expected_sha256: &str) -> Result<Self, ComposeError> {
        if !executable.is_absolute()
            || expected_sha256.len() != 64
            || !expected_sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(ComposeError::InvalidRequest(
                "absolute executable and lowercase SHA-256 required".into(),
            ));
        }
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
        }
        let file = options
            .open(executable)
            .map_err(|source| io(executable, source))?;
        if !file
            .metadata()
            .map_err(|source| io(executable, source))?
            .is_file()
        {
            return Err(ComposeError::InvalidRequest(
                "structural executable must be a regular file".into(),
            ));
        }
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let result = file
                .take((TOOL_LIMIT + 1) as u64)
                .read_to_end(&mut bytes)
                .map(|_| bytes);
            // A stalled filesystem reader may finish after admission expires.
            crate::warn_unrecorded("deliver bounded executable bytes", sender.send(result));
        });
        let bytes = receive_tool_bytes(receiver, Duration::from_secs(3), executable)?;
        if bytes.len() > TOOL_LIMIT || digest(&bytes) != expected_sha256 {
            return Err(ComposeError::InvalidRequest(
                "structural executable size or digest mismatch".into(),
            ));
        }
        let root = tempfile::tempdir().map_err(|source| io(Path::new("<engine>"), source))?;
        let copied = root.path().join(if cfg!(windows) {
            "mergiraf.exe"
        } else {
            "mergiraf"
        });
        std::fs::write(&copied, &bytes).map_err(|source| io(&copied, source))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&copied, std::fs::Permissions::from_mode(0o500))
                .map_err(|source| io(&copied, source))?;
        }
        let engine = Self {
            root,
            executable: copied,
            sha256: expected_sha256.to_string(),
        };
        let observed = output_limited(
            engine.command().arg("--version"),
            Duration::from_secs(3),
            4096,
        )
        .map_err(|source| io(&engine.executable, source))?;
        match observed {
            LimitedOutput::Completed(output)
                if output.status.success()
                    && output.stdout == format!("mergiraf {MERGIRAF_VERSION}\n").as_bytes() =>
            {
                Ok(engine)
            }
            _ => Err(ComposeError::InvalidRequest(
                "structural executable version unavailable or mismatched".into(),
            )),
        }
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    pub(super) fn command(&self) -> Command {
        let mut command = Command::new(&self.executable);
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.root.path())
            .env("XDG_CACHE_HOME", self.root.path())
            .env("NO_COLOR", "1")
            .current_dir(self.root.path());
        command
    }
}
