//! Creating a run directory.

use super::*;

impl CommandTemp {
    /// A fresh run directory under the session scratch `scratch`, or `None`
    /// (counted) when the command keeps the inherited temp folder.
    pub(crate) fn create(scratch: &Path) -> Option<Self> {
        let inherited = runs_inside(
            scratch,
            std::env::var_os(COMMAND_TEMP_ENV).as_deref(),
            std::env::var_os("TMPDIR").as_deref(),
        );
        Self::create_in(scratch, &alias_bases(), inherited)
            .inspect_err(Unavailable::record)
            .ok()
    }

    /// [`Self::create`] with the alias bases and the inheritance named.
    pub(crate) fn create_in(
        scratch: &Path,
        alias_bases: &[PathBuf],
        inherited: bool,
    ) -> Result<Self, Unavailable> {
        let _span = crate::phase_telemetry::span("command_temp_create");
        if inherited {
            return Err(Unavailable::Inherited);
        }
        let live = scratch.join(LIVE_CONTAINER);
        private_directory(&live).map_err(|cause| {
            Unavailable::Failed(CreateFailure {
                step: "live_container",
                cause,
            })
        })?;
        let pid = std::process::id();
        let created_ms = u64::try_from(crate::clock::epoch_ms().max(0)).unwrap_or(0);
        let mut made = None;
        for _ in 0..CREATE_ATTEMPTS {
            let nonce = RUN_NONCE.fetch_add(1, Ordering::Relaxed);
            let name = format!("r{created_ms:x}-{pid:x}-{nonce:x}");
            match std::fs::DirBuilder::new()
                .mode(0o700)
                .create(live.join(&name))
            {
                Ok(()) => {
                    made = Some(name);
                    break;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(Unavailable::Failed(CreateFailure::io("run_dir", &error)));
                }
            }
        }
        let name = made.ok_or(Unavailable::Failed(CreateFailure {
            step: "run_dir",
            cause: "no_name",
        }))?;
        let run = live.join(&name);
        let metadata = std::fs::symlink_metadata(&run)
            .map_err(|error| Unavailable::Failed(CreateFailure::io("inspect", &error)))?;
        let mut temp = Self {
            scratch: scratch.to_path_buf(),
            name,
            device: metadata.dev(),
            inode: metadata.ino(),
            alias: None,
        };
        if run.as_os_str().len() > TMPDIR_PATH_MAX {
            // On failure `temp` is dropped, which removes the empty run.
            temp.alias = Some(make_alias(alias_bases, &run)?);
            crate::phase_telemetry::add("command_temp_alias_created", Duration::ZERO);
        }
        crate::phase_telemetry::add("command_temp_created", Duration::ZERO);
        Ok(temp)
    }
}
