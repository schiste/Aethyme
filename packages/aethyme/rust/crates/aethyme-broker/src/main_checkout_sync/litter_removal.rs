//! Sweeping leftover broker files: this removes them.

use super::*;

impl LitterSweep {
    fn keep(&mut self, name: &str, reason: &'static str) {
        *self.kept_by_reason.entry(reason).or_default() += 1;
        if self.kept.len() < BLOCKING_PATH_LIMIT {
            self.kept.push(format!("{name}: {reason}"));
        }
    }
}

/// Count `n` occurrences of `name` in the command's phase metrics.
pub(super) fn add_count(name: &'static str, n: u64) {
    for _ in 0..n.min(10_000) {
        crate::phase_telemetry::add(name, Duration::ZERO);
    }
}

pub(super) fn age_of(metadata: &std::fs::Metadata, now: SystemTime) -> Option<Duration> {
    now.duration_since(metadata.modified().ok()?).ok()
}

/// Remove the broker's own leftovers from `<main_root>/.aethyme/`, bounded
/// and failing closed:
///
/// - `.gc.lock.<pid>.<nanos>`: the PID file `GcLock::acquire` stages and
///   hard-links into place, then removes. It leaks only when its process is
///   killed in between. Removed when older than an hour (by its name and its
///   modification time), its PID is dead or names a process that started
///   after the file was written (a reused PID), and `gc.lock` does not name
///   that same live process.
/// - `.operator-<release>-maintenance-hold-<n>-<hex>/`: a maintenance hold an
///   operator workflow leaves beside the broker's state. Removed only when
///   its `manifest.json` says `phase: complete` for this repository, it has
///   been complete for a day, and it holds nothing but that manifest and its
///   `item-<n>.json` records. No broker operation references these
///   directories, so a complete manifest is the release marker.
///
/// Anything else, any entry that is not a plain file or directory, and
/// anything that cannot be proven is left and reported.
pub(crate) fn sweep_broker_litter(main_root: &Path, now: SystemTime) -> LitterSweep {
    let mut sweep = LitterSweep::default();
    let state = main_root.join(".aethyme");
    let Ok(entries) = std::fs::read_dir(&state) else {
        return sweep;
    };
    let gc_lock_holder = std::fs::read_to_string(state.join("gc.lock"))
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok());
    for entry in entries.flatten().take(LITTER_SCAN_LIMIT) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if let Some((pid, nanos)) = parse_gc_lock_staging_name(&name) {
            match judge_gc_lock_staging(&path, pid, nanos, gc_lock_holder, now) {
                Ok(()) => match std::fs::remove_file(&path) {
                    Ok(()) => sweep.swept += 1,
                    Err(_) => sweep.keep(&name, "remove_failed"),
                },
                Err(reason) => sweep.keep(&name, reason),
            }
        } else if is_maintenance_hold_name(&name) {
            match judge_maintenance_hold(&path, main_root, now) {
                Ok(files) => {
                    let removed = files.iter().all(|file| std::fs::remove_file(file).is_ok())
                        && std::fs::remove_dir(&path).is_ok();
                    if removed {
                        sweep.swept += 1;
                    } else {
                        sweep.keep(&name, "remove_failed");
                    }
                }
                Err(reason) => sweep.keep(&name, reason),
            }
        }
    }
    add_count("main_checkout_litter_swept", sweep.swept);
    for (reason, count) in &sweep.kept_by_reason {
        add_count(
            match *reason {
                "pid_alive" => "main_checkout_litter_kept_pid_alive",
                "too_young" => "main_checkout_litter_kept_too_young",
                "lock_held" => "main_checkout_litter_kept_lock_held",
                "hold_incomplete" => "main_checkout_litter_kept_hold_incomplete",
                "hold_recent" => "main_checkout_litter_kept_hold_recent",
                "unknown_content" => "main_checkout_litter_kept_unknown_content",
                "remove_failed" => "main_checkout_litter_kept_remove_failed",
                _ => "main_checkout_litter_kept_other",
            },
            *count,
        );
    }
    sweep
}
