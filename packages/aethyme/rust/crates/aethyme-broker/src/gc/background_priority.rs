//! Lowest scheduling priority for the detached cleanup worker.
//!
//! Unattended deletion should never compete with the work a person or an agent
//! is waiting on. The worker lowers its own CPU and disk I/O priority once,
//! before it opens the broker, and every child it later spawns (Git included)
//! inherits the lowered state. Each platform call is best effort: a refusal is
//! reported in telemetry and the worker continues at the rate limit alone.

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
use other_platform as platform;

mod child_process;
mod database_lock;
mod io_switch;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod other_platform;
mod policy_values;
mod priority_types;
mod retirement_lane;
mod scheduled_sweep;
mod trash_deleter;

pub(crate) use child_process::{git_child_wants_ordinary_io, raise_child_before_exec};
pub(crate) use database_lock::{
    LoweredPriority, raise_for_database_lock, restore_after_database_lock,
};
pub(crate) use io_switch::{
    set_storage_migration_io, set_trash_deleter_io_yield, trash_deleter_io_switch,
};
use policy_values::{IO_POLICY_CHANGES, note_io_policy_change};
pub(crate) use policy_values::{
    TRASH_DELETER_DARWIN_BG, TRASH_DELETER_IOPOL_IMPORTANT, TRASH_DELETER_IOPOL_SCOPE_PROCESS,
    TRASH_DELETER_IOPOL_THROTTLE, TRASH_DELETER_NICE,
};
pub(crate) use priority_types::lower_current_process;
pub use priority_types::{BackgroundPriority, DeleterPriority};
pub(crate) use retirement_lane::{raise_for_retirement_lane, raise_for_retirement_lane_with};
#[cfg(test)]
pub(crate) use scheduled_sweep::is_scheduled_sweep_tick;
pub(crate) use scheduled_sweep::raise_for_scheduled_sweep;
#[cfg(any(test, target_os = "macos"))]
pub(crate) use scheduled_sweep::raise_for_scheduled_sweep_with;
pub(crate) use trash_deleter::raise_for_trash_deleter;
#[cfg(any(test, target_os = "macos"))]
pub(crate) use trash_deleter::raise_for_trash_deleter_with;

/// The disk I/O policy of this process, as a label for telemetry:
/// macOS `throttle`, `utility`, `standard`, `important`, `passive` or
/// `default`; Linux `idle`, `best_effort`, `realtime` or `none`;
/// `unknown` elsewhere or when it cannot be read.
pub(crate) fn current_io_policy() -> &'static str {
    platform::current_io_policy()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The trash deleter leaves the macOS background band, sets the
    /// process-scope disk policy to `IOPOL_IMPORTANT` (never throttled) and
    /// lowers CPU niceness instead; a refused policy call is reported.
    #[test]
    fn the_trash_deleter_asks_for_unthrottled_process_io() {
        let calls = std::cell::RefCell::new(Vec::new());
        let priority = raise_for_trash_deleter_with(
            |band| {
                calls.borrow_mut().push(format!("darwin_bg {band}"));
                true
            },
            |scope, policy| {
                calls
                    .borrow_mut()
                    .push(format!("iopolicy scope {scope} policy {policy}"));
                true
            },
            |nice| {
                calls.borrow_mut().push(format!("nice {nice}"));
                true
            },
        );
        assert_eq!(
            calls.into_inner(),
            vec!["darwin_bg 0", "iopolicy scope 0 policy 1", "nice 10"]
        );
        assert_eq!(priority.io_policy, "important");
        assert!(priority.darwin_bg_cleared && priority.cpu_niced);
        let refused = raise_for_trash_deleter_with(|_| false, |_, _| false, |_| false);
        assert_eq!(refused.io_policy, "unchanged");
        assert!(!current_io_policy().is_empty());
    }

    /// The deleter drops to the throttle while foreground work runs on its
    /// volume and returns to `important` after; a process that was never
    /// raised is left alone in both directions.
    #[test]
    fn the_trash_deleter_yields_its_disk_only_from_important() {
        assert_eq!(
            trash_deleter_io_switch("important", false, true),
            Some(true)
        );
        assert_eq!(
            trash_deleter_io_switch("important", true, false),
            Some(false)
        );
        assert_eq!(trash_deleter_io_switch("important", true, true), None);
        assert_eq!(trash_deleter_io_switch("important", false, false), None);
        assert_eq!(trash_deleter_io_switch("throttle", false, true), None);
        assert_eq!(trash_deleter_io_switch("idle", false, true), None);
        assert_eq!(trash_deleter_io_switch("unknown", true, false), None);
    }

    /// Only a Git read is known read-only; a write, a deletion, an unknown
    /// subcommand and a bare option list keep the throttle.
    #[test]
    fn git_subcommands_are_classified_read_only_conservatively() {
        use crate::git::git_subcommand_is_read_only as read_only;
        assert!(read_only(&[
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "status",
            "-z"
        ]));
        assert!(read_only(&["-C", "/w", "rev-parse", "HEAD"]));
        assert!(read_only(&["diff", "--binary"]));
        assert!(read_only(&["worktree", "list", "--porcelain"]));
        assert!(read_only(&["config", "--get", "user.name"]));
        assert!(!read_only(&["worktree", "remove", "--force", "/w"]));
        assert!(!read_only(&["worktree", "prune"]));
        assert!(!read_only(&["commit", "-m", "x"]));
        assert!(!read_only(&["gc", "--auto"]));
        assert!(!read_only(&["config", "user.name", "x"]));
        assert!(!read_only(&["update-ref", "--stdin"]));
        assert!(!read_only(&["bundle", "create", "-", "HEAD"]));
        assert!(!read_only(&["some-new-command"]));
        assert!(!read_only(&["-c", "a=b"]));
    }

    /// A Git child runs at an ordinary disk priority only for a throttled
    /// process and never for a Git deletion.
    #[test]
    fn only_a_throttled_processes_git_reads_get_ordinary_io() {
        assert!(git_child_wants_ordinary_io("throttle", false));
        assert!(
            !git_child_wants_ordinary_io("throttle", true),
            "a deletion keeps its pace"
        );
        assert!(!git_child_wants_ordinary_io("important", false));
        assert!(!git_child_wants_ordinary_io("idle", false));
    }

    /// The retirement lane leaves the background band, asks for an ordinary
    /// process's disk policy (`IOPOL_IMPORTANT`) and lowers CPU niceness.
    #[test]
    fn the_retirement_lane_asks_for_ordinary_process_io() {
        let calls = std::cell::RefCell::new(Vec::new());
        let priority = raise_for_retirement_lane_with(
            |band| {
                calls.borrow_mut().push(format!("darwin_bg {band}"));
                true
            },
            |scope, policy| {
                calls
                    .borrow_mut()
                    .push(format!("iopolicy scope {scope} policy {policy}"));
                true
            },
            |nice| {
                calls.borrow_mut().push(format!("nice {nice}"));
                true
            },
        );
        assert_eq!(
            calls.into_inner(),
            vec!["darwin_bg 0", "iopolicy scope 0 policy 1", "nice 10"]
        );
        assert_eq!(priority.io_policy, "important");
        let refused = raise_for_retirement_lane_with(|_| false, |_, _| false, |_| false);
        assert_eq!(refused.io_policy, "unchanged");
    }

    /// The scheduled service's `gc sweep` tick leaves launchd's background
    /// throttling with the retirement lane's calls, niceness 10 included
    /// (it stays below foreground work); an operator's `gc sweep` and any
    /// other command under the service markers make no call at all.
    #[test]
    fn only_the_scheduled_sweep_tick_leaves_background_throttling() {
        let args = |words: &[&str]| words.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        let sweep = args(&["gc", "sweep", "--json"]);
        assert!(is_scheduled_sweep_tick(&sweep, true));
        assert!(!is_scheduled_sweep_tick(&sweep, false), "operator sweep");
        assert!(!is_scheduled_sweep_tick(&args(&["gc", "storage"]), true));
        assert!(!is_scheduled_sweep_tick(&args(&["status", "--json"]), true));
        assert!(!is_scheduled_sweep_tick(&[], true));

        let calls = std::cell::RefCell::new(Vec::new());
        let raised = raise_for_scheduled_sweep_with(
            true,
            |band| {
                calls.borrow_mut().push(format!("darwin_bg {band}"));
                true
            },
            |scope, policy| {
                calls
                    .borrow_mut()
                    .push(format!("iopolicy scope {scope} policy {policy}"));
                true
            },
            |nice| {
                calls.borrow_mut().push(format!("nice {nice}"));
                true
            },
        );
        assert_eq!(
            calls.take(),
            vec!["darwin_bg 0", "iopolicy scope 0 policy 1", "nice 10"]
        );
        assert_eq!(raised.map(|p| p.io_policy), Some("important"));

        let untouched = raise_for_scheduled_sweep_with(
            false,
            |_| {
                calls.borrow_mut().push("darwin_bg".into());
                true
            },
            |_, _| {
                calls.borrow_mut().push("iopolicy".into());
                true
            },
            |_| {
                calls.borrow_mut().push("nice".into());
                true
            },
        );
        assert_eq!(untouched, None);
        assert!(calls.into_inner().is_empty(), "no call outside the tick");
    }
}
