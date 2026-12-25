//! The exclusive file lock and its release.

use super::*;

/// An exclusive lock held on an open file until the guard drops.
#[derive(Debug)]
pub(crate) struct ExclusiveFileLock {
    pub(super) file: File,
    /// Set on a repository lifecycle claim: when and how it was acquired, so
    /// dropping the guard records the hold and clears the holder record.
    pub(super) lifecycle_held_since: Option<(Instant, LifecycleClaimKind)>,
    /// A background claim's lane and the source line that asked for it, so
    /// a long hold names its holder on the metric line.
    pub(super) lifecycle_holder: Option<(&'static str, &'static std::panic::Location<'static>)>,
}

impl ExclusiveFileLock {
    /// Block until `file` is locked exclusively.
    pub(crate) fn acquire(file: File) -> io::Result<Self> {
        file.lock()?;
        Ok(Self {
            file,
            lifecycle_held_since: None,
            lifecycle_holder: None,
        })
    }

    /// Write who holds the lock into the lock file, so a waiter can name its
    /// holder. Only ever written while the lock is held.
    pub(crate) fn record_holder(&self, holder: &str) -> io::Result<()> {
        use std::os::unix::fs::FileExt;
        self.file.set_len(0)?;
        self.file.write_all_at(holder.as_bytes(), 0)
    }

    /// Empty the holder line, still under the lock, so the next holder never
    /// appears to be this one before it records itself.
    pub(crate) fn clear_holder(&self) -> io::Result<()> {
        self.file.set_len(0)
    }
}

/// A background lifecycle hold at least this long is counted on its own.
const LONG_BACKGROUND_LIFECYCLE_HOLD: std::time::Duration = std::time::Duration::from_secs(5);

impl Drop for ExclusiveFileLock {
    fn drop(&mut self) {
        if let Some((since, kind)) = self.lifecycle_held_since {
            let held = since.elapsed();
            crate::phase_telemetry::add("lifecycle_lock_held", held);
            // A background hold long enough to keep a foreground command
            // waiting, counted with its time, so a slow `finish` or `start`
            // can be traced to its holder.
            if kind != LifecycleClaimKind::Foreground && held >= LONG_BACKGROUND_LIFECYCLE_HOLD {
                crate::phase_telemetry::add("lifecycle_lock_held_background_long", held);
                // Which claim it was: its lane and the source line that
                // asked for it (an operation's place in Aethyme's own
                // source, never a path or id of the user's).
                let holder = self.lifecycle_holder.map_or_else(
                    || "unknown".to_string(),
                    |(lane, location)| {
                        let file = location.file();
                        let file = file.rsplit_once("/src/").map_or(file, |(_, rest)| rest);
                        format!("{lane} {file}:{}", location.line())
                    },
                );
                crate::phase_telemetry::add_keyed(
                    "lifecycle_lock_background_long_holders",
                    &holder,
                    held,
                );
            }
            if kind == LifecycleClaimKind::Foreground {
                crate::phase_telemetry::attach(
                    "lifecycle_lock",
                    serde_json::json!({
                        "held_ms": u64::try_from(held.as_millis()).unwrap_or(u64::MAX),
                    }),
                );
            }
            // Still under the lock: the next waiter must not read this holder.
            self.clear_holder().ok();
        }
        // Closing the descriptor would release the lock anyway; unlocking
        // first makes the release independent of any duplicated descriptor.
        let _ = self.file.unlock();
    }
}
