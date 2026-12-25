//! Installing the run state for the length of a run.

use super::*;

/// Resolutions installed by active [`RunScope`]s: (canonical root,
/// resolution, scopes holding it).
type Installed = Vec<(PathBuf, Arc<RunState>, usize)>;

static INSTALLED: Mutex<Installed> = Mutex::new(Vec::new());

pub(crate) fn installed_for(main_root: &Path) -> Option<Arc<RunState>> {
    let installed = INSTALLED.lock().ok()?;
    if installed.is_empty() {
        return None;
    }
    if let Some((_, resolution, _)) = installed.iter().find(|(root, _, _)| root == main_root) {
        return Some(resolution.clone());
    }
    let canonical = main_root.canonicalize().ok()?;
    installed
        .iter()
        .find(|(root, _, _)| *root == canonical)
        .map(|(_, resolution, _)| resolution.clone())
}

/// One worker run's `[cleanup]` source for one repository, visible to every
/// thread of the process until dropped. Nested scopes for the same root
/// share the first resolution.
pub(crate) struct RunScope {
    pub(super) root: PathBuf,
}

impl RunScope {
    /// Resolve once (counted and timed in the phase metrics) and install it.
    pub(crate) fn enter(main_root: &Path) -> Self {
        let root = main_root
            .canonicalize()
            .unwrap_or_else(|_| main_root.to_path_buf());
        if let Ok(mut installed) = INSTALLED.lock()
            && let Some(entry) = installed
                .iter_mut()
                .find(|(existing, _, _)| *existing == root)
        {
            entry.2 += 1;
            return Self { root };
        }
        let resolution = {
            let _span = crate::phase_telemetry::span("cleanup_config_resolve");
            resolve(&root)
        };
        crate::phase_telemetry::add(resolution.counter(), Duration::ZERO);
        let source = if resolution.uses_default_branch() {
            "default_branch"
        } else {
            "working_copy"
        };
        crate::phase_telemetry::attach(
            "cleanup_config",
            serde_json::json!({
                "source": source,
                "reason": resolution.reason,
                "default_differs": resolution.default_differs,
            }),
        );
        if let Ok(mut installed) = INSTALLED.lock() {
            installed.push((root.clone(), Arc::new(RunState::new(resolution)), 1));
        }
        Self { root }
    }
}

impl Drop for RunScope {
    fn drop(&mut self) {
        if let Ok(mut installed) = INSTALLED.lock()
            && let Some(index) = installed.iter().position(|(root, _, _)| *root == self.root)
        {
            installed[index].2 -= 1;
            if installed[index].2 == 0 {
                installed.remove(index);
            }
        }
    }
}
