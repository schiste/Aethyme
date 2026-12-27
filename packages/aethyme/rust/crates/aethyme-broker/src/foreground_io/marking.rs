//! Entering foreground work by writing a marker.

use super::*;

impl ForegroundIoMark {
    /// Mark foreground work of `kind` (`preparation`, `gate`) writing on the
    /// volume holding `path`. `None` when there is no host state directory or
    /// the marker cannot be written.
    pub(crate) fn enter(kind: &str, path: &Path) -> Option<Self> {
        Self::enter_in(&marker_directory()?, kind, path)
    }

    /// The marker directory beneath a host state directory the caller already
    /// holds (a broker's own captured context), never the process environment.
    pub(crate) fn directory_under(host_state_dir: &Path) -> PathBuf {
        host_state_dir.join(DIRECTORY)
    }

    pub(crate) fn enter_in(directory: &Path, kind: &str, path: &Path) -> Option<Self> {
        let device = device_of(path)?;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        std::fs::create_dir_all(directory).ok()?;
        let pid = std::process::id();
        let start = process_start(pid).unwrap_or(0);
        let marker = directory.join(marker_name(device, pid, start, sequence));
        std::fs::write(&marker, kind).ok()?;
        crate::phase_telemetry::add("foreground_io_marked", std::time::Duration::ZERO);
        Some(Self { path: marker })
    }
}
