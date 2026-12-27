//! Which volumes foreground work is writing to right now.
//!
//! A dependency install or a gate is work an agent waits on. Unattended bulk
//! deletion on the same volume competes with it for the disk: measured on an
//! external volume, a 30-minute offline install used about 6 s of child CPU
//! while the checkout trash catch-up removed 17.7 GB beside it. The install
//! was starved for I/O, not CPU.
//!
//! Foreground work leaves one marker file per run in the host state
//! directory, named for the volume (device number) it writes to, its process
//! and that process's start time. Unattended deleters read the directory
//! once per slice and yield the disk while a live marker names a volume they
//! delete on. A marker counts for nothing, and is removed by the next reader,
//! when its process is gone, when the pid now names another process (its
//! start time differs: a SIGKILLed broker's pid reused), or when it is older
//! than [`MAX_MARKER_AGE`], so a crashed run never pins a deleter in its
//! yielding state.
//!
//! Everything here is advisory and best effort: a marker that cannot be
//! written only means the deleter does not yield.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

mod activity;
mod devices;
mod marker_names;
mod marking;
mod processes;

pub(crate) use activity::active_on;
#[cfg(test)]
pub(crate) use activity::active_on_in;
use activity::marker_directory;
#[cfg(test)]
pub(crate) use activity::process_matches;
#[cfg(unix)]
pub(crate) use devices::device_of;
#[cfg(not(unix))]
pub(crate) use devices::device_of;
use marker_names::marker_name;
use marker_names::parse_marker_name;
#[cfg(unix)]
use processes::process_alive;
#[cfg(not(unix))]
use processes::process_alive;
use processes::process_start;

/// The marker directory beneath the host state directory.
const DIRECTORY: &str = "run/foreground-io";

/// At most this many entries are read per check (every one is judged and a
/// dead one pruned); a directory that holds more is treated as "foreground
/// work is running" rather than walked further.
const MAX_SCANNED_MARKERS: usize = 4096;

/// A marker older than this is ignored and removed whatever its process:
/// longer than any preparation step or gate command is expected to run, so
/// only a leaked marker reaches it, and a leak costs a deleter at most this
/// long in its yielding state.
pub(crate) const MAX_MARKER_AGE: Duration = Duration::from_secs(4 * 60 * 60);

/// The process a marker names: its pid and start time (0 when the platform
/// cannot say, which then trusts the pid alone).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MarkerProcess {
    pub(crate) pid: u32,
    pub(crate) start: u64,
}

/// One live foreground run's marker. Removed on drop.
#[derive(Debug)]
pub(crate) struct ForegroundIoMark {
    path: PathBuf,
}

impl Drop for ForegroundIoMark {
    fn drop(&mut self) {
        // Best effort: a marker left behind names a process that is gone,
        // which readers ignore and remove.
        std::fs::remove_file(&self.path).ok();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        pub(crate) static DIRECTORY_OVERRIDE: RefCell<Option<PathBuf>> =
            const { RefCell::new(None) };
    }

    #[test]
    fn marker_names_round_trip_and_reject_other_files() {
        assert_eq!(
            parse_marker_name(&marker_name(42, 7, 99, 3)),
            Some((42, MarkerProcess { pid: 7, start: 99 }))
        );
        assert_eq!(parse_marker_name("42-7-3"), None);
        assert_eq!(parse_marker_name("42-7-99-3-1"), None);
        assert_eq!(parse_marker_name(".DS_Store"), None);
    }

    /// A live marker on the deleter's volume makes it yield; one on another
    /// volume does not; a dead process's marker counts for nothing and is
    /// removed; dropping the mark ends the yield.
    #[cfg(unix)]
    #[test]
    fn only_a_live_marker_on_the_same_volume_counts() {
        let host = tempfile::tempdir().unwrap();
        let directory = host.path().join(DIRECTORY);
        let worktree = tempfile::tempdir().unwrap();
        let device = device_of(worktree.path()).expect("a unix path has a device");
        let now = SystemTime::now();
        let mark = ForegroundIoMark::enter_in(&directory, "preparation", worktree.path())
            .expect("marker written");
        assert!(active_on_in(&directory, &[device], now, process_matches));
        assert!(!active_on_in(
            &directory,
            &[device.wrapping_add(1)],
            now,
            process_matches
        ));

        let dead = directory.join(marker_name(device, 999_999, 1, 0));
        std::fs::write(&dead, "gate").unwrap();
        drop(mark);
        assert!(!active_on_in(&directory, &[device], now, |process| {
            process.pid != 999_999
        }));
        assert!(!dead.exists(), "a dead process's marker is removed");
        assert!(!active_on_in(&directory, &[device], now, |_| true));
    }

    /// A SIGKILLed run's pid reused by another process: same pid, another
    /// start time, so the marker is not live and is removed.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_reused_pid_does_not_keep_a_marker_live() {
        let pid = std::process::id();
        let start = process_start(pid).expect("this process has a start time");
        assert!(process_matches(MarkerProcess { pid, start }));
        assert!(!process_matches(MarkerProcess {
            pid,
            start: start.wrapping_add(1),
        }));

        let host = tempfile::tempdir().unwrap();
        let directory = host.path().join(DIRECTORY);
        std::fs::create_dir_all(&directory).unwrap();
        let reused = directory.join(marker_name(5, pid, start.wrapping_add(1), 0));
        std::fs::write(&reused, "preparation").unwrap();
        assert!(!active_on_in(
            &directory,
            &[5],
            SystemTime::now(),
            process_matches
        ));
        assert!(!reused.exists());
    }

    /// A marker older than the cap is ignored and removed even when its
    /// process still matches.
    #[test]
    fn an_expired_marker_is_ignored_and_removed() {
        let host = tempfile::tempdir().unwrap();
        let directory = host.path().join(DIRECTORY);
        std::fs::create_dir_all(&directory).unwrap();
        let marker = directory.join(marker_name(5, 7, 9, 0));
        std::fs::write(&marker, "gate").unwrap();
        let now = SystemTime::now();
        assert!(active_on_in(&directory, &[5], now, |_| true));
        let later = now + MAX_MARKER_AGE + Duration::from_secs(60);
        assert!(!active_on_in(&directory, &[5], later, |_| true));
        assert!(!marker.exists());
    }

    /// Dead markers anywhere in the directory are pruned before the answer,
    /// even when a live one on the volume comes first.
    #[test]
    fn every_dead_marker_is_pruned_before_answering() {
        let host = tempfile::tempdir().unwrap();
        let directory = host.path().join(DIRECTORY);
        std::fs::create_dir_all(&directory).unwrap();
        for sequence in 0..300 {
            std::fs::write(directory.join(marker_name(5, 1, 1, sequence)), "gate").unwrap();
        }
        std::fs::write(directory.join(marker_name(5, 2, 2, 0)), "gate").unwrap();
        assert!(active_on_in(
            &directory,
            &[5],
            SystemTime::now(),
            |process| { process.pid == 2 }
        ));
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 1);
    }

    #[test]
    fn no_marker_directory_means_no_foreground_work() {
        let host = tempfile::tempdir().unwrap();
        assert!(!active_on_in(
            &host.path().join("absent"),
            &[1],
            SystemTime::now(),
            |_| true
        ));
        assert!(!active_on(&[1]));
    }
}
