//! The largest consumers of space.

use super::*;

/// The largest directories a developer can act on, each measured within
/// its own small budget.
pub(super) fn top_consumers(roots: &Roots, deadline: Instant) -> Vec<Consumer> {
    let _span = crate::phase_telemetry::span("host_janitor_top_consumers");
    let mut paths: Vec<PathBuf> =
        rules::child_directories(&roots.home.join("Library/Application Support"))
            .into_iter()
            .map(|(_, path)| path)
            .collect();
    paths.push(roots.caches());
    paths.push(roots.home.join("Library/Developer"));
    // Scratchpads count only under a trusted agent temp root, and each
    // only when it is trusted itself.
    if roots.scratch_root_distrust().is_none() {
        paths.extend(
            rules::child_directories(&roots.agent_temp.join("s"))
                .into_iter()
                .map(|(_, path)| path)
                .filter(|path| scratch::untrusted_directory(path, roots.owner_uid).is_none()),
        );
    }
    let mut measured: Vec<Consumer> = Vec::new();
    for path in paths {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let each = deadline.min(now + Duration::from_secs(10));
        if let Some(usage) = crate::disk_headroom::directory_usage_bounded(&path, each) {
            measured.push(Consumer {
                path,
                bytes: usage.bytes,
            });
        }
    }
    measured.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    measured.truncate(5);
    measured
}
