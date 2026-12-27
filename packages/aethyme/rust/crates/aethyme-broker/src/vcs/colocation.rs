//! Detecting jj and colocating a checkout.

use super::*;

impl VcsBackend {
    /// Resolve `[vcs].backend` (`auto` by default) for one repository.
    pub fn detect(repository_root: &Path) -> Result<Self, String> {
        let configured =
            crate::config_source::read_config_toml(&repository_root.join(".aethyme"), "config")
                .map_err(|error| error.to_string())?
                .map(|(_, text)| {
                    text.parse::<toml::Value>()
                        .map_err(|error| error.to_string())
                })
                .transpose()?
                .and_then(|value| {
                    value
                        .get("vcs")?
                        .get("backend")?
                        .as_str()
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| "auto".into());

        match configured.as_str() {
            "git" => Ok(Self::GitOnly),
            "jj" => Ok(Self::JjColocated),
            "auto" if repository_root.join(".jj").exists() || jj_is_available() => {
                Ok(Self::JjColocated)
            }
            "auto" => Ok(Self::GitOnly),
            other => Err(format!(
                "[vcs].backend must be `auto`, `jj` or `git`, found {other:?}"
            )),
        }
    }

    /// Initialize JJ in colocated mode once, serialized across concurrent starts.
    pub fn ensure_colocated(self, repository_root: &Path) -> Result<(), String> {
        if self == Self::GitOnly {
            return Ok(());
        }
        let lock_dir = repository_root.join(".aethyme/run");
        fs::create_dir_all(&lock_dir).map_err(|error| error.to_string())?;
        let lock = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(lock_dir.join("jj-init.lock"))
            .map_err(|error| error.to_string())?;
        {
            let _span = crate::phase_telemetry::span("jj_init_lock_wait");
            lock.lock().map_err(|error| error.to_string())?;
        }
        if repository_root.join(".jj").exists() {
            let status = jj_colocation_status(repository_root)?;
            if colocation_status_is_enabled(&status) {
                return Ok(());
            }
            if !status.to_ascii_lowercase().contains("not colocated") {
                return Err(format!(
                    "could not determine JJ colocation status: {status}"
                ));
            }
            run_jj_in_canonical_checkout(repository_root, &["git", "colocation", "enable"])?;
            let status = jj_colocation_status(repository_root)?;
            return colocation_status_is_enabled(&status)
                .then_some(())
                .ok_or_else(|| format!("JJ colocation enable did not take effect: {status}"));
        }
        run_jj_in_canonical_checkout(repository_root, &["git", "init", "--colocate"])?;
        if !repository_root.join(".jj").exists() {
            return Err("`jj git init --colocate` succeeded without creating .jj".into());
        }
        let status = jj_colocation_status(repository_root)?;
        colocation_status_is_enabled(&status)
            .then_some(())
            .ok_or_else(|| format!("JJ initialization did not produce colocation: {status}"))
    }
}

fn jj_colocation_status(repository_root: &Path) -> Result<String, String> {
    // This probe reads only the repository layout. Snapshotting the canonical
    // checkout here needlessly scans it on every broker start.
    run_jj_in_canonical_checkout(
        repository_root,
        &["--ignore-working-copy", "git", "colocation", "status"],
    )
}

pub(super) fn colocation_status_is_enabled(status: &str) -> bool {
    status
        .to_ascii_lowercase()
        .contains("currently colocated with git")
}
