//! Slices of rotation recovery.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
/// Drive recovery slices until recovery completes, a slice makes no progress,
/// recovery fails for a reason other than time, or the overall ceiling
/// passes. `slice` receives its deadline and a heartbeat it must call before
/// each recovery mutation; the heartbeat forwards to `progress(false)` so the
/// lease stays renewed inside a slice, and `progress(true)` runs between
/// slices.
pub(super) fn run_rotation_recovery_slices(
    mut slice: impl FnMut(
        Instant,
        &mut dyn FnMut() -> std::io::Result<()>,
    ) -> Result<rotation_debt::RecoveryProgress, rotation_debt::RecoveryError>,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
    observe: &mut dyn FnMut(usize),
    limits: SharedCacheRecoveryLimits,
) -> Result<rotation_debt::RecoveryProgress, RotationRecoveryStop> {
    let started = Instant::now();
    let mut entries_reclaimed = 0usize;
    let mut found_debt = false;
    let mut slices = 0usize;
    loop {
        slices += 1;
        let mut heartbeat_error = None;
        let result = {
            let mut heartbeat = || match progress(false) {
                Ok(()) => Ok(()),
                Err(error) => {
                    let source = std::io::Error::other(error.to_string());
                    heartbeat_error = Some(error);
                    Err(source)
                }
            };
            slice(Instant::now() + limits.slice, &mut heartbeat)
        };
        if let Some(error) = heartbeat_error {
            return Err(RotationRecoveryStop::Heartbeat(error));
        }
        let (slice_progress, failure) = match result {
            Ok(slice_progress) => (slice_progress, None),
            Err(error) => (error.progress, Some(error.source)),
        };
        entries_reclaimed = entries_reclaimed.saturating_add(slice_progress.entries_reclaimed);
        cache_activity::observe(entries_reclaimed as u64, None);
        found_debt |= slice_progress.found_debt;
        observe(slice_progress.entries_reclaimed);
        let reason = match failure {
            None if slice_progress.complete => {
                return Ok(rotation_debt::RecoveryProgress {
                    found_debt,
                    complete: true,
                    bytes_reclaimed: slice_progress.bytes_reclaimed,
                    entries_reclaimed,
                });
            }
            None => RotationRecoveryStopReason::Stopped,
            Some(source) if source.kind() == std::io::ErrorKind::TimedOut => {
                if slice_progress.entries_reclaimed == 0 {
                    RotationRecoveryStopReason::NoProgress(source)
                } else if started.elapsed() >= limits.max_total {
                    RotationRecoveryStopReason::TotalLimit(source, limits.max_total)
                } else {
                    progress(true).map_err(RotationRecoveryStop::Heartbeat)?;
                    continue;
                }
            }
            Some(source) => RotationRecoveryStopReason::Failed(source),
        };
        return Err(RotationRecoveryStop::Incomplete(
            RotationRecoveryIncomplete {
                entries_reclaimed,
                slices,
                elapsed: started.elapsed(),
                reason,
            },
        ));
    }
}
