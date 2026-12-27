//! Removing the layout of a checkout that is gone.

use super::*;

/// Remove one gone checkout's layout when its marker directory is empty:
/// the retirement hook. Takes both locks without waiting, re-checks under
/// them that the path is absent and the markers empty, and removes the layout
/// as the whole-inventory pass does. Returns whether a layout was removed.
pub(crate) fn remove_layout_of_gone_checkout(
    primary_root: &Path,
    checkout: &Path,
) -> io::Result<bool> {
    struct NoWorld;
    impl InventoryWorld for NoWorld {
        fn prepare_process_use(&self) {}
        fn checkout_use(&self, _: &Path) -> CheckoutUse {
            CheckoutUse::Unknown
        }
        fn recorded_volumes(&self, _: &str) -> Vec<RecordedVolume> {
            Vec::new()
        }
        fn owner_quiet(&self, _: &Path) -> bool {
            false
        }
        fn session_path_for_key(&self, _: &str) -> Option<PathBuf> {
            None
        }
        fn open_session_holds_key(&self, _: &str) -> bool {
            false
        }
    }
    if !cfg!(unix) {
        return Ok(false);
    }
    let Some(runtime_dir) = existing_runtime_directory(primary_root)? else {
        return Ok(false);
    };
    let limits = InventoryLimits {
        start_at: None,
        quiet: Duration::MAX,
        removal_cap: usize::MAX,
        deadline: None,
        apply: true,
    };
    let mut allow = |_: Option<Instant>| true;
    let mut note = |_: u64| {};
    let mut pacing = InventoryPacing {
        before: &mut allow,
        after: &mut note,
    };
    let mut run = Run {
        runtime_dir: &runtime_dir,
        world: &NoWorld,
        limits: &limits,
        pacing: &mut pacing,
        report: InventoryReport {
            applied: true,
            ..InventoryReport::default()
        },
        stop: false,
        primary_device: directory_identity(&primary_root_of(&runtime_dir)?)?.device,
        // The hook also runs inside the GC worker and bypasses the pacer for
        // its few unlinks, which are already charged with the checkout
        // removal: nothing to permit.
        permits: u64::MAX,
        key_removed: 0,
    };
    // The caller's session is cleaned, so no open session holds the key.
    for variant in checkout_path_variants(checkout) {
        let key = checkout_key(&variant)?;
        let mut parts = KeyParts::default();
        for (suffix, flag) in [
            (".lock", &mut parts.lock),
            (".init.lock", &mut parts.init),
            (".markers", &mut parts.markers),
        ] {
            *flag = path_exists(&runtime_dir.join(format!("{key}{suffix}")))?;
        }
        if parts.lock || parts.init || parts.markers {
            run.gone_key(&key, &parts, &variant);
        }
    }
    Ok(run.report.layout_removed > 0)
}

impl Run<'_, '_> {
    /// [`Self::key`] for a caller that knows the checkout path and that it is
    /// gone: markers are never touched, only an empty layout is removed.
    fn gone_key(&mut self, key: &str, parts: &KeyParts, checkout: &Path) {
        let init_path = self.runtime_dir.join(format!("{key}.init.lock"));
        let lock_path = self.runtime_dir.join(format!("{key}.lock"));
        let marker_dir = self.runtime_dir.join(format!("{key}.markers"));
        let LockTry::Got(init) = self.try_lock(&init_path, parts.init) else {
            return;
        };
        let lock = match self.try_lock(&lock_path, parts.lock) {
            LockTry::Got(lock) => Some(lock),
            LockTry::Absent => None,
            LockTry::Held | LockTry::Failed => return,
        };
        // Under both locks: still absent (the caller removed the checkout
        // itself, so its existing parent is proof enough that its volume is
        // present), and nothing in the marker directory.
        let volume = VolumeEvidence {
            primary_device: self.primary_device,
            recorded: Vec::new(),
            trust_existing_parent: true,
        };
        if !path_is_absent(checkout, &volume) {
            return;
        }
        match fs::read_dir(&marker_dir) {
            Ok(mut entries) => {
                if entries.next().is_some() {
                    return;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => {
                self.report.failed += 1;
                return;
            }
        }
        self.remove_layout(&marker_dir, &lock_path, &init_path, lock, init);
    }
}
