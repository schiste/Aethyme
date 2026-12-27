//! The client side of the daemon socket.

use super::*;

impl RuntimeBundlePin {
    pub fn engine_path(&self) -> PathBuf {
        self.managed_root
            .join("versions")
            .join(&self.bundle_name)
            .join("aethyme-engine-cli")
    }

    /// Pin the exact bundle containing a directly invoked engine executable.
    /// If the public selector now resolves to another build, refuse startup.
    pub fn for_current_executable(expected_identity: &str) -> Result<Option<Self>, String> {
        let executable = std::env::current_exe()
            .map_err(|error| format!("locate engine executable: {error}"))?;
        Self::for_executable(&executable, expected_identity)
    }

    /// Pin the validated managed pair containing `executable`. This also
    /// supports library callers that already have an exact engine path and
    /// must not rediscover it through a mutable selector.
    pub fn for_executable(
        executable: &Path,
        expected_identity: &str,
    ) -> Result<Option<Self>, String> {
        let resolved = match fs::canonicalize(executable) {
            Ok(path) => path,
            Err(error) if path_is_managed_install(executable) => {
                return Err(format!(
                    "resolve managed engine executable {}: {error}",
                    executable.display()
                ));
            }
            Err(_) => return Ok(None),
        };
        let Some((managed_root, bundle_name)) = managed_bundle_location(executable, &resolved)?
        else {
            return Ok(None);
        };
        let _update_lock = acquire_shared_update_lock(&managed_root)?;
        let mut budget =
            RuntimeValidationBudget::new(Duration::from_secs(8), MAX_RUNTIME_BINARY_BYTES * 2);
        let pair = validate_runtime_bundle_pair(
            &managed_root,
            &bundle_name,
            expected_identity,
            &mut budget,
        )?
        .ok_or_else(|| {
            "managed engine bundle does not match its running build identity; start through the installed router so it can resolve a matching pair, or run `aethyme update apply` and retry".to_string()
        })?;
        if pair.engine_path != resolved {
            return Err("current engine path is not the validated versioned runtime binary".into());
        }
        Self::acquire_shared(&managed_root, &bundle_name)
            .map(Some)
            .map_err(|error| format!("pin managed engine bundle: {error}"))
    }
}
