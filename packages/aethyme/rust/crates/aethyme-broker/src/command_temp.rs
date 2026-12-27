//! A temp directory per command the broker runs for a session.
//!
//! A repository's pre-push hook, gate, install or exec command makes its
//! scratch with `mktemp` under `$TMPDIR`. Inherited unchanged, that is the
//! system temp folder, and whatever an interrupted (timed out, killed) or
//! careless command leaves there belongs to nothing and stays forever. So
//! every such command gets `TMPDIR`, `TMP` and `TEMP` pointing at a fresh
//! directory the broker created for that one run:
//!
//! `<session scratch>/tmp/r<ms>-<pid>-<n>`
//!
//! inside the session scratch directory ([`crate::session_scratch`]), which
//! is on the same volume as the session's checkout (so a tool that makes a
//! file under `$TMPDIR` and renames it into the checkout still renames, never
//! copies).
//!
//! When the command ends, whatever way it ends (the guard is dropped after
//! the supervision that reaps the command), an empty run directory is
//! removed with one `rmdir`, together with its alias. A non-empty one stays
//! where it is, alias included, so a process the command left behind keeps
//! its `$TMPDIR`; the broker only writes a finished-run marker for it in the
//! broker-owned sibling container `<session scratch>/tmp-done/` (never
//! inside the run, where the command could forge or delete it). The checkout
//! retirement run moves marked runs into the pool's checkout trash after its
//! open-file observation, removes their alias then, and the paced host
//! deleter unlinks them later. Nothing here unlinks a file of a run. A run
//! the broker never got to finish (the broker itself was killed) stays
//! inside the session scratch, which goes with the session: that is the
//! backstop.
//!
//! Unix socket paths are limited to 104 bytes on macOS (108 on Linux), and a
//! session scratch path on the busiest machine is about 130 bytes. A tool
//! that creates a socket under `$TMPDIR` (SSH and GPG agents, Python
//! multiprocessing, tmux) would fail there. When the run directory's path is
//! longer than [`TMPDIR_PATH_MAX`], the command gets a short alias instead: a
//! symbolic link `/tmp/ae<uid>/<6 hex>` to the run directory, in a private
//! directory owned by this user (the inherited temp folder is the fallback
//! base when that one is unusable). The kernel follows the link when a socket
//! is bound, so only the alias's length counts, and every byte written still
//! lands on the scratch volume. Links left by a killed broker are pruned once
//! their target is gone. When no alias fits, the command keeps the inherited
//! temp folder (counter `command_temp_path_too_long`).
//!
//! A command started inside such a run (a gate in the pre-push hook a push
//! started) inherits the run's directory rather than nesting another one.
//!
//! A repository whose tools need the system temp folder opts out in
//! `.aethyme/config.toml`:
//!
//! ```toml
//! [command_temp]
//! enabled = false
//! ```

use std::collections::BTreeMap;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

mod aliases;
mod creation;
mod finishing;
mod markers;
mod names;
mod policy;
mod pressure;
mod private_dirs;
mod unavailable;
mod usage;

pub(crate) use aliases::alias_bases;
#[cfg(test)]
use aliases::alias_name;
use aliases::make_alias;
#[cfg(test)]
use aliases::prune_dangling_aliases;
use finishing::runs_inside;
use markers::write_marker;
use names::is_alias_name;
pub(crate) use names::is_run_name;
pub(crate) use policy::remember_enabled;
pub(crate) use policy::remembered_enabled;
pub(crate) use pressure::pressured;
pub(crate) use pressure::pressured_counts;
pub(crate) use pressure::take_retirement_wanted;
use private_dirs::private_directory;
pub(crate) use private_dirs::remove_alias;
use private_dirs::uid;

/// The variables pointed at the run directory.
pub(crate) const TEMP_VARIABLES: [&str; 3] = ["TMPDIR", "TMP", "TEMP"];

/// Names the run directory a command was given, so a command it starts
/// inherits the run instead of nesting one.
pub(crate) const COMMAND_TEMP_ENV: &str = "AETHYME_COMMAND_TEMP_DIR";

/// Live and finished runs, inside the session scratch directory.
pub(crate) const LIVE_CONTAINER: &str = "tmp";

/// Finished-run markers, inside the session scratch directory.
pub(crate) const DONE_CONTAINER: &str = "tmp-done";

/// The longest temp path handed to a command: 40 of the 104 bytes a macOS
/// socket path may hold stay free for the names tools add under it.
pub(crate) const TMPDIR_PATH_MAX: usize = 64;

/// The preferred alias base: short and the same on every Unix host.
const ALIAS_ROOT: &str = "/tmp";

/// Alias names are this many lowercase hex digits.
const ALIAS_NAME_LEN: usize = 6;

/// Dangling alias links examined per new alias, at most.
const ALIAS_PRUNE_SCAN_MAX: usize = 128;

/// Attempts at a fresh name when one is taken.
const CREATE_ATTEMPTS: u32 = 8;

/// Longest accepted run name.
const RUN_NAME_MAX: usize = 48;

/// Largest marker read back.
pub(crate) const MARKER_MAX_BYTES: usize = 4096;

/// Finished runs of one session at or above which the retirement run is
/// requested instead of waiting for its periodic pass.
pub(crate) const RETIREMENT_REQUEST_RUNS: usize = 16;

/// Bytes of finished runs of one session at or above which the retirement
/// run is requested.
pub(crate) const RETIREMENT_REQUEST_BYTES: u64 = 1024 * 1024 * 1024;

/// How long finishing a run may spend measuring it.
const FINISH_MEASURE_BUDGET: Duration = Duration::from_millis(100);

static RUN_NONCE: AtomicU64 = AtomicU64::new(0);

/// A run finished in this process past a threshold: the next broker step
/// that can, requests the retirement run.
static RETIREMENT_WANTED: AtomicBool = AtomicBool::new(false);

/// Whether the repository of each session resolved in this process opted
/// out, for commands spawned where only the session id is at hand (gates).
static ENABLED_FOR_COMMANDS: Mutex<BTreeMap<i64, bool>> = Mutex::new(BTreeMap::new());

/// `[command_temp]` in `.aethyme/config.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct CommandTempPolicy {
    /// Give commands the broker runs for a session their own temp directory
    /// (default true).
    pub(crate) enabled: bool,
}

impl Default for CommandTempPolicy {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// What the broker writes about a finished, non-empty run, beside it in the
/// done container: the run's identity, its alias, and what finishing
/// measured.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FinishedMarker {
    pub(crate) device: u64,
    pub(crate) inode: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) alias: Option<PathBuf>,
    /// Bytes measured at finish (a lower bound when not `complete`).
    pub(crate) bytes: u64,
    pub(crate) complete: bool,
}

/// Why a command keeps the inherited temp folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Unavailable {
    /// It runs inside another run, whose directory it inherits.
    Inherited,
    /// Neither the run directory nor an alias fits [`TMPDIR_PATH_MAX`].
    PathTooLong,
    /// A directory or link could not be made: which, and why.
    Failed(CreateFailure),
}

/// Where creating a run failed and why, counted under `<step>.<cause>` in
/// the `command_temp_create_failures` attachment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CreateFailure {
    /// `live_container`, `run_dir`, `inspect` or `alias`.
    pub(crate) step: &'static str,
    /// [`crate::checkout_trash::errno_cause`], `not_private` or `no_name`.
    pub(crate) cause: &'static str,
}

/// One command's temp directory. Dropping it finishes the run.
#[derive(Debug)]
pub(crate) struct CommandTemp {
    scratch: PathBuf,
    name: String,
    device: u64,
    inode: u64,
    alias: Option<PathBuf>,
}

impl Drop for CommandTemp {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> (tempfile::TempDir, PathBuf) {
        let owner = tempfile::tempdir().unwrap();
        let scratch = std::fs::canonicalize(owner.path()).unwrap().join("scratch");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&scratch)
            .unwrap();
        (owner, scratch)
    }

    /// A scratch directory whose run paths are always over the limit.
    fn long_scratch() -> (tempfile::TempDir, PathBuf) {
        let (owner, scratch) = scratch();
        let deep = scratch.join("a-long-directory-name-that-pushes-the-path-past-the-limit");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&deep)
            .unwrap();
        (owner, deep)
    }

    /// A short alias base, as `/tmp` is.
    fn short_base() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("ct")
            .tempdir_in("/tmp")
            .unwrap()
    }

    /// A base exactly `length` bytes long, like the macOS per-user temp
    /// folder (49 bytes).
    fn base_of_length(owner: &Path, length: usize) -> PathBuf {
        let prefix = owner.as_os_str().len() + 1;
        assert!(length > prefix, "{owner:?} is too long for {length}");
        let base = owner.join("b".repeat(length - prefix));
        std::fs::create_dir(&base).unwrap();
        assert_eq!(base.as_os_str().len(), length);
        base
    }

    fn env_of(temp: &CommandTemp) -> BTreeMap<String, String> {
        temp.environment().into_iter().collect()
    }

    fn done_marker(scratch: &Path, run: &Path) -> PathBuf {
        scratch.join(DONE_CONTAINER).join(run.file_name().unwrap())
    }

    #[test]
    fn policy_defaults_on_and_refuses_unknown_keys() {
        assert!(CommandTempPolicy::from_config_text("").unwrap().enabled);
        assert!(
            !CommandTempPolicy::from_config_text("[command_temp]\nenabled = false\n")
                .unwrap()
                .enabled
        );
        assert!(CommandTempPolicy::from_config_text("[command_temp]\nenable = false\n").is_err());
    }

    #[test]
    fn run_and_alias_names_are_the_brokers_only() {
        assert!(is_run_name("r19a2b-4f2-0"));
        assert!(!is_run_name("r19a2b-4f2"));
        assert!(!is_run_name("r19a2b-4f2-0/.."));
        assert!(!is_run_name("tmp.XYZ"));
        assert!(is_alias_name("04f2a1"));
        assert!(is_alias_name(&alias_name()));
        assert!(!is_alias_name("ssh-agent"));
        assert!(!is_alias_name("4f2a1"));
    }

    #[test]
    fn storage_pressure_is_the_gate_headroom() {
        let gib = 1024 * 1024 * 1024;
        assert!(pressured_counts(Some(gib), None));
        assert!(pressured_counts(Some(100 * gib), Some(10)));
        assert!(!pressured_counts(Some(100 * gib), Some(10_000_000)));
        assert!(!pressured_counts(None, None), "unknown is not pressure");
    }

    #[test]
    fn alias_bases_start_with_tmp() {
        assert_eq!(alias_bases()[0], PathBuf::from("/tmp"));
    }

    /// The child sees the run directory (or its alias) in every temp
    /// variable, and what it writes there is on the scratch's volume.
    #[test]
    fn a_child_gets_the_run_directory_as_its_temp_folder() {
        let (_owner, scratch) = scratch();
        let base = short_base();
        let temp = CommandTemp::create_in(&scratch, &[base.path().to_path_buf()], false).unwrap();
        let environment = env_of(&temp);
        let tmpdir = temp.tmpdir().to_string_lossy().into_owned();
        for key in TEMP_VARIABLES {
            assert_eq!(environment.get(key), Some(&tmpdir), "{key}");
        }
        assert_eq!(environment.get(COMMAND_TEMP_ENV), Some(&tmpdir));
        assert!(tmpdir.len() <= TMPDIR_PATH_MAX, "{tmpdir}");
        let mut child = std::process::Command::new("sh");
        child
            .arg("-c")
            .arg("f=$(mktemp \"$TMPDIR/leftover.XXXXXX\") && printf %s \"$f\"");
        temp.apply(&mut child);
        let output = child.output().unwrap();
        assert!(output.status.success());
        let made = PathBuf::from(String::from_utf8(output.stdout).unwrap());
        let name = made.file_name().unwrap();
        assert!(temp.run_dir().join(name).is_file(), "written in the run");
    }

    /// A run directory whose path is too long for sockets is handed out
    /// through a short link, removed with an empty run.
    #[test]
    fn a_long_run_path_gets_a_short_alias() {
        let (_owner, deep) = long_scratch();
        let base = short_base();
        let temp = CommandTemp::create_in(&deep, &[base.path().to_path_buf()], false).unwrap();
        assert!(temp.run_dir().as_os_str().len() > TMPDIR_PATH_MAX);
        let alias = temp.tmpdir();
        assert!(alias.starts_with(base.path()));
        assert!(alias.as_os_str().len() <= TMPDIR_PATH_MAX);
        assert_eq!(std::fs::read_link(&alias).unwrap(), temp.run_dir());
        let run = temp.run_dir();
        drop(temp);
        assert!(std::fs::symlink_metadata(&alias).is_err(), "alias removed");
        assert!(!run.exists(), "empty run removed");
    }

    /// The macOS per-user temp folder is 49 bytes: as a base it still fits
    /// an alias, sized on the actual alias path.
    #[test]
    fn a_49_byte_temp_base_still_yields_an_alias() {
        let (_owner, deep) = long_scratch();
        let owner = short_base();
        let base = base_of_length(owner.path(), 49);
        let temp = CommandTemp::create_in(&deep, std::slice::from_ref(&base), false).unwrap();
        let alias = temp.tmpdir();
        assert!(alias.starts_with(&base), "{alias:?}");
        assert_eq!(
            alias.as_os_str().len(),
            49 + 1 + format!("ae{}", uid()).len() + 1 + ALIAS_NAME_LEN
        );
        assert!(alias.as_os_str().len() <= TMPDIR_PATH_MAX, "{alias:?}");
    }

    /// `ae<uid>` replaced by a symbolic link is refused, and the next base
    /// is used; with no other base the command keeps the inherited folder.
    #[test]
    fn a_symlinked_alias_container_is_refused() {
        let (_owner, deep) = long_scratch();
        let base = short_base();
        let elsewhere = base.path().join("elsewhere");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&elsewhere)
            .unwrap();
        let linked = base.path().join("linked");
        std::fs::create_dir(&linked).unwrap();
        std::os::unix::fs::symlink(&elsewhere, linked.join(format!("ae{}", uid()))).unwrap();
        assert_eq!(
            CommandTemp::create_in(&deep, std::slice::from_ref(&linked), false).err(),
            Some(Unavailable::Failed(CreateFailure {
                step: "alias",
                cause: "not_private"
            }))
        );
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
        let fallback = base.path().join("fallback");
        std::fs::create_dir(&fallback).unwrap();
        let temp = CommandTemp::create_in(&deep, &[linked, fallback.clone()], false).unwrap();
        assert!(temp.tmpdir().starts_with(&fallback));
    }

    #[test]
    fn a_foreign_alias_container_is_refused() {
        let (_owner, deep) = long_scratch();
        let base = short_base();
        let container = base.path().join(format!("ae{}", uid()));
        std::fs::create_dir(&container).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&container, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(
            CommandTemp::create_in(&deep, &[base.path().to_path_buf()], false).err(),
            Some(Unavailable::Failed(CreateFailure {
                step: "alias",
                cause: "not_private"
            }))
        );
    }

    /// When no alias fits, the command keeps the inherited temp folder and
    /// nothing is left behind.
    #[test]
    fn a_too_long_alias_base_falls_back_to_the_inherited_folder() {
        let (_owner, deep) = long_scratch();
        assert_eq!(
            CommandTemp::create_in(&deep, std::slice::from_ref(&deep), false).err(),
            Some(Unavailable::PathTooLong)
        );
        let live = deep.join(LIVE_CONTAINER);
        assert_eq!(std::fs::read_dir(&live).unwrap().count(), 0, "run removed");
    }

    /// Only a marker that is still `TMPDIR` and names a live run of this
    /// same scratch makes a command inherit.
    #[test]
    fn only_a_run_of_the_same_scratch_is_inherited() {
        let (_owner, scratch) = scratch();
        let (_other_owner, other) = self::scratch();
        let base = short_base();
        let outer = CommandTemp::create_in(&scratch, &[base.path().to_path_buf()], false).unwrap();
        let tmpdir = outer.tmpdir();
        let given = Some(tmpdir.as_os_str());
        assert!(runs_inside(&scratch, given, given));
        assert!(!runs_inside(&other, given, given), "another session's run");
        assert!(!runs_inside(&scratch, given, Some("/tmp".as_ref())));
        assert!(!runs_inside(&scratch, None, given));
    }

    /// Through a real child: a process started with a run's environment
    /// sees it as its own run (no nesting); one without it does not.
    #[test]
    fn a_real_child_inside_a_run_inherits_it() {
        let (_owner, deep) = long_scratch();
        let base = short_base();
        let outer = CommandTemp::create_in(&deep, &[base.path().to_path_buf()], false).unwrap();
        let script = "printf '%s|%s' \"$AETHYME_COMMAND_TEMP_DIR\" \"$TMPDIR\"";
        let mut child = std::process::Command::new("sh");
        child.arg("-c").arg(script);
        outer.apply(&mut child);
        let output = String::from_utf8(child.output().unwrap().stdout).unwrap();
        let (marker, tmpdir) = output.split_once('|').unwrap();
        assert!(runs_inside(
            &deep,
            Some(marker.as_ref()),
            Some(tmpdir.as_ref())
        ));
        let mut plain = std::process::Command::new("sh");
        plain
            .arg("-c")
            .arg(script)
            .env_remove(COMMAND_TEMP_ENV)
            .env("TMPDIR", "/tmp");
        let output = String::from_utf8(plain.output().unwrap().stdout).unwrap();
        let (marker, tmpdir) = output.split_once('|').unwrap();
        assert!(!runs_inside(
            &deep,
            Some(marker.as_ref()).filter(|marker: &&std::ffi::OsStr| !marker.is_empty()),
            Some(tmpdir.as_ref())
        ));
    }

    /// A live container that is not private refuses, and the failure names
    /// its step and cause instead of a bare "failed".
    #[test]
    fn a_failed_create_names_its_step_and_cause() {
        let (_owner, scratch) = scratch();
        let live = scratch.join(LIVE_CONTAINER);
        std::fs::create_dir(&live).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&live, std::fs::Permissions::from_mode(0o755)).unwrap();
        let refused = CommandTemp::create_in(&scratch, &[PathBuf::from("/tmp")], false).err();
        assert_eq!(
            refused,
            Some(Unavailable::Failed(CreateFailure {
                step: "live_container",
                cause: "not_private"
            }))
        );
        let Some(Unavailable::Failed(failure)) = refused else {
            unreachable!()
        };
        assert_eq!(failure.key(), "live_container.not_private");
        // A missing scratch directory fails at the same step, by errno.
        let gone = scratch.join("gone");
        assert_eq!(
            CommandTemp::create_in(&gone, &[PathBuf::from("/tmp")], false).err(),
            Some(Unavailable::Failed(CreateFailure {
                step: "live_container",
                cause: "not_found"
            }))
        );
    }

    /// Concurrent commands of one session creating the containers at once
    /// never fail: the `mkdir` that loses sees `EEXIST` and checks the
    /// winner's directory.
    #[test]
    fn concurrent_creates_share_the_containers() {
        let (_owner, deep) = long_scratch();
        let base = short_base();
        let bases = vec![base.path().to_path_buf()];
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let handles = (0..8)
            .map(|_| {
                let deep = deep.clone();
                let bases = bases.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    CommandTemp::create_in(&deep, &bases, false).map(|temp| temp.run_dir())
                })
            })
            .collect::<Vec<_>>();
        for handle in handles {
            let run = handle.join().unwrap();
            assert!(run.is_ok(), "{run:?}");
        }
    }

    #[test]
    fn a_command_inside_a_run_inherits_it() {
        let (_owner, scratch) = scratch();
        assert_eq!(
            CommandTemp::create_in(&scratch, &[PathBuf::from("/tmp")], true).err(),
            Some(Unavailable::Inherited)
        );
        assert!(!scratch.join(LIVE_CONTAINER).exists());
    }

    /// Success, failure and timeout all end the same way: the guard drops
    /// after the command, an empty run goes with one rmdir, and a non-empty
    /// one stays in place, alias included, with a marker beside it.
    #[test]
    fn a_finished_run_is_removed_when_empty_and_marked_otherwise() {
        let (_owner, deep) = long_scratch();
        let base = short_base();
        let bases = [base.path().to_path_buf()];
        // Replace the shell for the timeout case. Killing only a waiting
        // shell leaves sleep holding the test harness output descriptors.
        for (script, expected_code) in [
            ("exit 0", Some(0)),
            ("exit 3", Some(3)),
            ("exec sleep 5", None),
        ] {
            let empty = CommandTemp::create_in(&deep, &bases, false).unwrap();
            let empty_run = empty.run_dir();
            let full = CommandTemp::create_in(&deep, &bases, false).unwrap();
            let full_run = full.run_dir();
            let full_alias = full.tmpdir();
            let mut child = std::process::Command::new("sh");
            child.arg("-c").arg(format!(
                "mktemp -d \"$TMPDIR/build.XXXXXX\" >/dev/null; {script}"
            ));
            full.apply(&mut child);
            let mut child = child.spawn().unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            let (status, timed_out) = loop {
                if let Some(status) = child.try_wait().unwrap() {
                    break (status, false);
                }
                if Instant::now() >= deadline {
                    child.kill().unwrap();
                    break (child.wait().unwrap(), true);
                }
                std::thread::sleep(Duration::from_millis(20));
            };
            assert_eq!(timed_out, expected_code.is_none(), "{script}");
            assert_eq!(status.code(), expected_code, "{script}");
            drop(empty);
            drop(full);
            assert!(!empty_run.exists(), "{script}: empty run removed");
            assert!(full_run.is_dir(), "{script}: the run stays in place");
            assert_eq!(
                std::fs::read_link(&full_alias).unwrap(),
                full_run,
                "{script}: a process left behind keeps its TMPDIR"
            );
            let marker: FinishedMarker =
                serde_json::from_slice(&std::fs::read(done_marker(&deep, &full_run)).unwrap())
                    .unwrap();
            assert_eq!(marker.alias.as_deref(), Some(full_alias.as_path()));
            let metadata = std::fs::metadata(&full_run).unwrap();
            assert_eq!(
                (marker.device, marker.inode),
                (metadata.dev(), metadata.ino())
            );
            assert!(!marker.large(), "{script}: {marker:?}");
        }
    }

    /// A directory that is not the one the guard created is never touched.
    #[test]
    fn a_swapped_run_directory_is_left_alone() {
        let (_owner, scratch) = scratch();
        let temp = CommandTemp::create_in(&scratch, &[PathBuf::from("/tmp")], false).unwrap();
        let run = temp.run_dir();
        let replacement = scratch.join("replacement");
        std::fs::create_dir(&replacement).unwrap();
        std::fs::write(replacement.join("keep.txt"), b"not the broker's").unwrap();
        std::fs::remove_dir(&run).unwrap();
        std::fs::rename(&replacement, &run).unwrap();
        drop(temp);
        assert!(run.join("keep.txt").is_file());
        assert!(!scratch.join(DONE_CONTAINER).exists());
    }

    /// Only dangling links of the broker's naming are pruned.
    #[test]
    fn only_dangling_broker_aliases_are_pruned() {
        let base = short_base();
        let container = base.path().join(format!("ae{}", uid()));
        private_directory(&container).unwrap();
        let live_target = base.path().join("live");
        std::fs::create_dir(&live_target).unwrap();
        std::os::unix::fs::symlink(base.path().join("gone"), container.join("00000a")).unwrap();
        std::os::unix::fs::symlink(&live_target, container.join("00000b")).unwrap();
        std::os::unix::fs::symlink(base.path().join("gone"), container.join("other")).unwrap();
        std::fs::write(container.join("00000c"), b"a file").unwrap();
        prune_dangling_aliases(&container);
        assert!(std::fs::symlink_metadata(container.join("00000a")).is_err());
        assert!(std::fs::symlink_metadata(container.join("00000b")).is_ok());
        assert!(std::fs::symlink_metadata(container.join("other")).is_ok());
        assert!(container.join("00000c").is_file());
    }

    #[test]
    fn an_alias_is_removed_only_when_it_still_names_its_run() {
        let base = short_base();
        let run = base.path().join("run");
        let other = base.path().join("other");
        let alias = base.path().join("alias");
        std::os::unix::fs::symlink(&other, &alias).unwrap();
        assert!(!remove_alias(&alias, &run));
        assert!(std::fs::symlink_metadata(&alias).is_ok());
        std::fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(&run, &alias).unwrap();
        assert!(remove_alias(&alias, &run));
        std::fs::create_dir(&alias).unwrap();
        assert!(!remove_alias(&alias, &run), "a directory is never removed");
    }
}
