//! Repository VCS capability selection and bounded Jujutsu commands.

use std::fs::{self, OpenOptions};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::jj_workspace_lock::{Patience, WorkspaceLock, acquire};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VcsBackend {
    GitOnly,
    JjColocated,
}

impl VcsBackend {
    /// Resolve `[vcs].backend` (`auto` by default) for one repository.
    pub fn detect(repository_root: &Path) -> Result<Self, String> {
        let configured =
            crate::config_source::read_config_toml(&repository_root.join(".aethyme"), "config")
                .map_err(|error| error.to_string())?
                .map(|(_, text)| {
                    text.parse::<toml::Value>()
                        .map_err(|error| error.to_string())
                })
                .transpose()?
                .and_then(|value| {
                    value
                        .get("vcs")?
                        .get("backend")?
                        .as_str()
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| "auto".into());

        match configured.as_str() {
            "git" => Ok(Self::GitOnly),
            "jj" => Ok(Self::JjColocated),
            "auto" if repository_root.join(".jj").exists() || jj_is_available() => {
                Ok(Self::JjColocated)
            }
            "auto" => Ok(Self::GitOnly),
            other => Err(format!(
                "[vcs].backend must be `auto`, `jj` or `git`, found {other:?}"
            )),
        }
    }

    /// Initialize JJ in colocated mode once, serialized across concurrent starts.
    pub fn ensure_colocated(self, repository_root: &Path) -> Result<(), String> {
        if self == Self::GitOnly {
            return Ok(());
        }
        let lock_dir = repository_root.join(".aethyme/run");
        fs::create_dir_all(&lock_dir).map_err(|error| error.to_string())?;
        let lock = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(lock_dir.join("jj-init.lock"))
            .map_err(|error| error.to_string())?;
        {
            let _span = crate::phase_telemetry::span("jj_init_lock_wait");
            lock.lock().map_err(|error| error.to_string())?;
        }
        if repository_root.join(".jj").exists() {
            let status = jj_colocation_status(repository_root)?;
            if colocation_status_is_enabled(&status) {
                return Ok(());
            }
            if !status.to_ascii_lowercase().contains("not colocated") {
                return Err(format!(
                    "could not determine JJ colocation status: {status}"
                ));
            }
            run_jj_in_canonical_checkout(repository_root, &["git", "colocation", "enable"])?;
            let status = jj_colocation_status(repository_root)?;
            return colocation_status_is_enabled(&status)
                .then_some(())
                .ok_or_else(|| format!("JJ colocation enable did not take effect: {status}"));
        }
        run_jj_in_canonical_checkout(repository_root, &["git", "init", "--colocate"])?;
        if !repository_root.join(".jj").exists() {
            return Err("`jj git init --colocate` succeeded without creating .jj".into());
        }
        let status = jj_colocation_status(repository_root)?;
        colocation_status_is_enabled(&status)
            .then_some(())
            .ok_or_else(|| format!("JJ initialization did not produce colocation: {status}"))
    }

    /// Materialize a workspace after the caller has verified colocation.
    pub(crate) fn add_workspace(
        self,
        repository_root: &Path,
        name: &str,
        destination: &Path,
        revision: &str,
    ) -> Result<(), String> {
        self.add_workspace_within(
            repository_root,
            name,
            destination,
            revision,
            JJ_ADD_LOCK_WAIT,
        )
    }

    /// [`Self::add_workspace`] giving up after `wait` behind one holder of the
    /// workspace lock with an error naming it, instead of queueing without end.
    pub(crate) fn add_workspace_within(
        self,
        repository_root: &Path,
        name: &str,
        destination: &Path,
        revision: &str,
        wait: Duration,
    ) -> Result<(), String> {
        if self == Self::GitOnly {
            return Err("JJ workspace requested while the Git-only backend is active".into());
        }
        let path = destination
            .to_str()
            .ok_or_else(|| "JJ workspace destination is not valid UTF-8".to_string())?;
        crate::jj_workspace_add::add(repository_root, name, path, revision, wait)
    }

    pub(crate) fn forget_workspace(self, repository_root: &Path, name: &str) -> Result<(), String> {
        self.forget_workspace_within(repository_root, name, JJ_FORGET_LOCK_WAIT)
    }

    /// [`Self::forget_workspace`] giving up after `wait` for the workspace
    /// lock. Forgetting runs in cleanup and retirement while they hold the
    /// repository lifecycle lock; a `jj workspace add` of a large checkout on
    /// a slow volume holds the workspace lock for minutes, and an unbounded
    /// wait here kept every `broker start` queued behind one retirement for
    /// 40 to 50 minutes. The caller preserves the checkout and tries again on
    /// a later pass.
    pub(crate) fn forget_workspace_within(
        self,
        repository_root: &Path,
        name: &str,
        wait: Duration,
    ) -> Result<(), String> {
        if self == Self::GitOnly {
            return Ok(());
        }
        WorkspaceForget::acquire(repository_root, name, wait)?.forget()
    }

    /// Forget a broker-created colocated workspace before its Git checkout is
    /// removed. Broker workspaces use the session branch suffix as their JJ
    /// name, so cleanup never guesses from an arbitrary adopted checkout path.
    pub(crate) fn forget_session_workspace(
        self,
        repository_root: &Path,
        branch: &str,
        worktree: &Path,
    ) -> Result<(), String> {
        if self == Self::GitOnly || !worktree.join(".jj").exists() {
            return Ok(());
        }
        self.forget_session_workspace_by_branch(repository_root, branch)
    }

    pub(crate) fn forget_session_workspace_by_branch(
        self,
        repository_root: &Path,
        branch: &str,
    ) -> Result<(), String> {
        if self == Self::GitOnly {
            return Ok(());
        }
        self.forget_workspace(repository_root, session_workspace_name(branch)?)
    }
}

/// JJ's own name for the workspace of the repository's main checkout.
const JJ_MAIN_WORKSPACE: &str = "default";

/// The JJ workspace name of a checkout directory or branch slug. Equal to
/// the slug, except for the one name JJ already gives the main checkout: a
/// session named `default` could not start, and forgetting its workspace
/// would have named the main one. Slugs never contain a dot.
pub(crate) fn workspace_name_for(slug: &str) -> &str {
    if slug == JJ_MAIN_WORKSPACE {
        "default.session"
    } else {
        slug
    }
}

fn session_workspace_name(branch: &str) -> Result<&str, String> {
    branch
        .strip_prefix("agent/")
        .filter(|name| !name.is_empty())
        .map(workspace_name_for)
        .ok_or_else(|| format!("spawned JJ workspace has no agent/<slug> branch: {branch}"))
}

/// Keep the same workspace lock from admission through the forget command.
/// Dropping the guard after a refused move leaves JJ metadata untouched.
pub(crate) struct WorkspaceForget<'a> {
    root: &'a Path,
    name: &'a str,
    _lock: WorkspaceLock,
}

impl<'a> WorkspaceForget<'a> {
    fn acquire(root: &'a Path, name: &'a str, wait: Duration) -> Result<Self, String> {
        let lock = acquire(root, "workspace forget", Patience::Total(wait))?;
        Ok(Self {
            root,
            name,
            _lock: lock,
        })
    }

    /// Waits a moment, no more: the caller holds the lifecycle lock. After
    /// one such wait in vain this process no longer waits, so a stuck holder
    /// costs a cleanup pass that moment once.
    pub(crate) fn try_retirement(root: &'a Path, branch: &'a str) -> Result<Self, String> {
        static WAITED_IN_VAIN: AtomicBool = AtomicBool::new(false);
        let wait = if WAITED_IN_VAIN.load(Ordering::Relaxed) {
            Duration::ZERO
        } else {
            JJ_RETIREMENT_LOCK_WAIT
        };
        let admitted = Self::acquire(root, session_workspace_name(branch)?, wait);
        if admitted.is_err() {
            WAITED_IN_VAIN.store(true, Ordering::Relaxed);
        }
        admitted
    }

    /// `--ignore-working-copy`: forgetting another workspace never needs a
    /// snapshot of the canonical checkout. With the snapshot, every forget
    /// the retirement lane and cleanup made on the busiest repository failed
    /// (20 of 20 in one morning), while the orphan lane's
    /// `--ignore-working-copy` forgets in the same worker all succeeded.
    ///
    /// Run from the registrar workspace when there is one: in the canonical
    /// checkout the forget exports refs, which opens every linked worktree.
    pub(crate) fn forget(self) -> Result<(), String> {
        run_jj_in_canonical_checkout(
            &crate::jj_registrar::directory(self.root),
            &[
                "--ignore-working-copy",
                "workspace",
                "forget",
                "--",
                self.name,
            ],
        )
        .map(|_| ())
    }
}

fn jj_colocation_status(repository_root: &Path) -> Result<String, String> {
    // This probe reads only the repository layout. Snapshotting the canonical
    // checkout here needlessly scans it on every broker start.
    run_jj_in_canonical_checkout(
        repository_root,
        &["--ignore-working-copy", "git", "colocation", "status"],
    )
}

fn colocation_status_is_enabled(status: &str) -> bool {
    status
        .to_ascii_lowercase()
        .contains("currently colocated with git")
}

/// Run `f` holding the JJ workspace lock, waiting at most `wait` for it: the
/// same lock `jj workspace add` holds, so no workspace is materialized while
/// `f` decides and forgets.
pub(crate) fn with_workspace_lock_within<T>(
    repository_root: &Path,
    wait: Duration,
    f: impl FnOnce() -> T,
) -> Result<T, String> {
    let _lock = acquire(
        repository_root,
        "orphan workspace forget",
        Patience::Total(wait),
    )?;
    Ok(f())
}

/// A forget that failed while its checkout was removed anyway: counted and
/// reported, never a reason to keep the checkout. The background orphan
/// lane (`jj_orphan_workspaces`) forgets the workspace on a later pass.
pub(crate) fn record_forget_failure(repository_root: &Path, what: &str, error: &str) {
    crate::phase_telemetry::add("jj_workspace_forget_failed", Duration::ZERO);
    crate::phase_telemetry::add(forget_failure_counter(error), Duration::ZERO);
    record_last_forget_failure(repository_root, what, error);
    crate::jj_orphan_workspaces::request_pass_soon(repository_root);
    eprintln!(
        "warning: aethyme could not forget the JJ workspace of {what}: {error}; the checkout is removed and the background cleanup forgets the workspace later"
    );
}

/// Where the last failed forget's message is kept: detached workers discard
/// their stderr, and the message is the only record of why JJ refused.
pub(crate) const LAST_FORGET_FAILURE_FILE: &str = ".aethyme/run/jj-workspace-forget-last-failure";
/// Bytes of a failure message kept.
const LAST_FORGET_FAILURE_MAX: usize = 4096;

/// The counter naming a forget failure's kind (never its text).
pub(crate) fn forget_failure_counter(error: &str) -> &'static str {
    if error.contains("JJ workspace lock stayed busy") {
        "jj_workspace_forget_failed_lock_busy"
    } else if error.contains("command limit") {
        "jj_workspace_forget_failed_timed_out"
    } else if error.starts_with("could not run jj") {
        "jj_workspace_forget_failed_not_run"
    } else if error.starts_with("jj ") && error.contains(" failed (") {
        "jj_workspace_forget_failed_jj_error"
    } else {
        "jj_workspace_forget_failed_other"
    }
}

/// Overwrite [`LAST_FORGET_FAILURE_FILE`] with this failure, bounded. Best
/// effort: the counters above already record that it failed.
fn record_last_forget_failure(repository_root: &Path, what: &str, error: &str) {
    let mut text = format!("{} {what}: {error}\n", crate::clock::epoch_ms());
    if text.len() > LAST_FORGET_FAILURE_MAX {
        let mut end = LAST_FORGET_FAILURE_MAX;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    let path = repository_root.join(LAST_FORGET_FAILURE_FILE);
    if let Some(parent) = path.parent()
        && fs::create_dir_all(parent).is_ok()
    {
        crate::warn_unrecorded(
            "record the JJ workspace forget failure",
            fs::write(&path, text),
        );
    }
}

/// How long a forget waits for the workspace lock before reporting it busy.
const JJ_FORGET_LOCK_WAIT: Duration = Duration::from_secs(10);

/// How long the retirement lane waits for the workspace lock before it leaves
/// a checkout for its next pass. A registration holds the lock for a second
/// or two; an immediate give-up kept 174 closed checkouts in two days, each of
/// which every JJ export then had to open.
const JJ_RETIREMENT_LOCK_WAIT: Duration = Duration::from_secs(3);

/// How long a workspace add waits behind any one holder of the workspace
/// lock. Longer than any holder runs: another add or a forget (a JJ command,
/// killed after 10 minutes) or the operation-history trim (only its abandon,
/// killed after [`crate::jj_op_history::ABANDON_LIMIT`]), so an add in a queue
/// that moves still runs, and a lock that never frees fails with a clear
/// error.
const JJ_ADD_LOCK_WAIT: Duration = Duration::from_secs(11 * 60);

/// Administrative commands in the canonical checkout must not turn its
/// untracked files into JJ working-copy changes or Git intent-to-add entries.
/// Keep normal snapshot behavior when a command runs inside an agent workspace.
pub(crate) fn run_jj_in_canonical_checkout(
    repository_root: &Path,
    args: &[&str],
) -> Result<String, String> {
    let mut command_args = vec!["--config", "snapshot.auto-track=none()"];
    command_args.extend_from_slice(args);
    run_jj(repository_root, &command_args)
}

pub(crate) fn run_jj(repository_root: &Path, args: &[&str]) -> Result<String, String> {
    run_jj_within(repository_root, args, Duration::from_secs(10 * 60))
}

/// [`run_jj_in_canonical_checkout`] with its own time limit.
pub(crate) fn run_jj_in_canonical_checkout_within(
    repository_root: &Path,
    args: &[&str],
    limit: Duration,
) -> Result<String, String> {
    let mut command_args = vec!["--config", "snapshot.auto-track=none()"];
    command_args.extend_from_slice(args);
    run_jj_within(repository_root, &command_args, limit)
}

/// Where `jj` is usually installed when it is not on the caller's `PATH`,
/// in order: Homebrew on Apple silicon, then Homebrew on Intel and manual
/// installs. An agent's shell or a launchd job can start the broker with a
/// `PATH` that lacks them, and every JJ step then failed with ENOENT
/// (`could not run jj ... workspace forget ...`).
const JJ_FALLBACK_PROGRAMS: &[&str] = &["/opt/homebrew/bin/jj", "/usr/local/bin/jj"];

/// A `Command` for `jj`: the one on `PATH` when there is one, otherwise
/// the first installed fallback ([`resolve_jj_program`]). Every broker JJ
/// command starts from here.
pub(crate) fn jj_command() -> Command {
    Command::new(resolve_jj_program(
        std::env::var_os("PATH").as_deref(),
        JJ_FALLBACK_PROGRAMS,
    ))
}

/// `jj` (resolved through `path` by the operating system, as before) when
/// an executable `jj` is in one of `path`'s directories, otherwise the
/// first executable of `fallbacks`, otherwise `jj` so the spawn fails as it
/// always did.
pub(crate) fn resolve_jj_program(
    path: Option<&std::ffi::OsStr>,
    fallbacks: &[&str],
) -> std::path::PathBuf {
    fn executable(candidate: &Path) -> bool {
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt as _;
        fs::metadata(candidate).is_ok_and(|metadata| {
            #[cfg(unix)]
            let runnable = metadata.permissions().mode() & 0o111 != 0;
            #[cfg(not(unix))]
            let runnable = true;
            metadata.is_file() && runnable
        })
    }
    let on_path = path
        .into_iter()
        .flat_map(std::env::split_paths)
        .any(|directory| executable(&directory.join("jj")));
    if on_path {
        return "jj".into();
    }
    fallbacks
        .iter()
        .map(std::path::PathBuf::from)
        .find(|candidate| executable(candidate))
        .unwrap_or_else(|| "jj".into())
}

/// A read of what JJ last recorded, for use right after a JJ command that
/// took this checkout's snapshot. Without the flag each read in a colocated
/// workspace snapshots, imports and exports again, and the export opens every
/// linked worktree of the repository under JJ's own lock.
pub(crate) fn run_jj_as_recorded(workspace: &Path, args: &[&str]) -> Result<String, String> {
    let mut recorded = vec!["--ignore-working-copy"];
    recorded.extend(args);
    run_jj(workspace, &recorded)
}

/// [`run_jj`] killed after `limit`.
pub(crate) fn run_jj_within(
    repository_root: &Path,
    args: &[&str],
    limit: Duration,
) -> Result<String, String> {
    let _span = crate::phase_telemetry::span("jj_command");
    let mut command = jj_command();
    command.args(args).current_dir(repository_root);
    let timed = std::env::var_os("JJ_LOG").is_none();
    if timed {
        command.env("JJ_LOG", crate::jj_lock_phases::LOG_FILTER);
    }
    let output = crate::bounded_output::output_within(&mut command, limit)
        .map_err(|error| format!("could not run jj {}: {error}", args.join(" ")))?
        .ok_or_else(|| {
            format!(
                "jj {} exceeded its {} s command limit",
                args.join(" "),
                limit.as_secs()
            )
        })?;
    let mut stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if timed {
        let day_micros = 24 * 3_600 * 1_000_000;
        let now = u64::try_from(crate::clock::epoch_ms()).unwrap_or(0) * 1_000 % day_micros;
        stderr = crate::jj_lock_phases::record_and_strip(&stderr, now);
    }
    if !output.status.success() {
        return Err(format!(
            "jj {} failed ({}): {}",
            args.join(" "),
            output.status,
            stderr.trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_string())
}

/// The paths whose content in the workspace's `@` differs from `git_head`,
/// one per line. An inspection: new files are left untracked, because JJ
/// would otherwise mark each one intent-to-add in the checkout's Git index.
/// Git status already reports them.
pub(crate) fn working_copy_changes(worktree: &Path, git_head: &str) -> Result<String, String> {
    run_jj(
        worktree,
        &[
            "--config",
            "snapshot.auto-track=none()",
            "diff",
            "--from",
            git_head,
            "--to",
            "@",
            "--name-only",
        ],
    )
}

pub(crate) fn parse_conflicted_file_paths_json(output: &str) -> Result<Vec<String>, String> {
    let mut files = serde_json::from_str::<Vec<String>>(output)
        .map_err(|error| format!("JJ returned invalid conflicted file JSON: {error}"))?;
    files.sort();
    files.dedup();
    Ok(files)
}

fn jj_is_available() -> bool {
    let _span = crate::phase_telemetry::span("jj_capability_check");
    let mut command = jj_command();
    command.arg("--version").stdout(std::process::Stdio::null());
    crate::bounded_output::output_within(&mut command, Duration::from_secs(2))
        .ok()
        .flatten()
        .is_some_and(|output| output.status.success())
}

/// Whether the ignored path `relative` is `.jj/` or an entry of it.
pub(crate) fn is_workspace_metadata_path(relative: &str) -> bool {
    relative.split('/').next() == Some(".jj")
}

/// [`is_shared_workspace_metadata`] for a caller that knows only the
/// checkout: the repository is the one the checkout's `.git` file names.
pub(crate) fn is_generated_workspace_metadata(worktree: &Path) -> bool {
    let main_root = || -> Option<std::path::PathBuf> {
        let pointer = fs::read_to_string(worktree.join(".git")).ok()?;
        let admin = worktree.join(pointer.strip_prefix("gitdir:")?.trim());
        let common = fs::read_to_string(admin.join("commondir")).ok()?;
        let common = admin.join(common.trim()).canonicalize().ok()?;
        Some(common.parent()?.to_path_buf())
    };
    main_root().is_some_and(|root| is_shared_workspace_metadata(&root, worktree))
}

/// What an interrupted removal may have left of a workspace's metadata:
/// nothing but the entries JJ generates, with the pointer, when it is still
/// there, naming this repository's store.
pub(crate) fn is_shared_workspace_residue(repository_root: &Path, worktree: &Path) -> bool {
    workspace_metadata(repository_root, worktree, MetadataCheck::Residue)
}

/// Recognize a linked workspace's generated metadata without treating an
/// independent JJ repository or unknown ignored files as disposable.
pub(crate) fn is_shared_workspace_metadata(repository_root: &Path, worktree: &Path) -> bool {
    workspace_metadata(repository_root, worktree, MetadataCheck::Complete)
}

#[derive(Clone, Copy, PartialEq)]
enum MetadataCheck {
    Complete,
    Residue,
}

fn workspace_metadata(repository_root: &Path, worktree: &Path, check: MetadataCheck) -> bool {
    fn known_entries(dir: &Path, names: &[&str], check: MetadataCheck) -> Option<()> {
        if !fs::symlink_metadata(dir).ok()?.is_dir() {
            return None;
        }
        let mut count = 0;
        for entry in fs::read_dir(dir).ok()? {
            let name = entry.ok()?.file_name();
            if !names.iter().any(|expected| name == *expected) {
                return None;
            }
            count += 1;
        }
        (check == MetadataCheck::Residue || count == names.len()).then_some(())
    }

    /// `true` when a residue check finds `path` already removed.
    fn gone(path: &Path, check: MetadataCheck) -> bool {
        check == MetadataCheck::Residue
            && fs::symlink_metadata(path)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    }

    fn bounded_text(path: &Path) -> Option<String> {
        use std::io::Read;

        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;

            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        if !fs::symlink_metadata(path).ok()?.is_file() {
            return None;
        }
        let file = options.open(path).ok()?;
        if !file.metadata().ok()?.is_file() {
            return None;
        }
        let mut content = String::new();
        file.take(4097).read_to_string(&mut content).ok()?;
        (content.len() <= 4096).then_some(content)
    }

    fn validate(repository_root: &Path, worktree: &Path, check: MetadataCheck) -> Option<()> {
        let metadata = worktree.join(".jj");
        let working_copy = metadata.join("working_copy");
        known_entries(&metadata, &[".gitignore", "repo", "working_copy"], check)?;
        if !gone(&working_copy, check) {
            known_entries(&working_copy, &["checkout", "tree_state", "type"], check)?;
        }
        for (path, expected) in [
            (metadata.join(".gitignore"), "/*\n"),
            (working_copy.join("type"), "local"),
        ] {
            if !gone(&path, check) && bounded_text(&path)? != expected {
                return None;
            }
        }
        for path in [
            working_copy.join("checkout"),
            working_copy.join("tree_state"),
        ] {
            if !gone(&path, check) && !fs::symlink_metadata(&path).ok()?.is_file() {
                return None;
            }
        }
        if gone(&metadata.join("repo"), check) {
            return Some(());
        }
        let pointer = bounded_text(&metadata.join("repo"))?;
        let source = metadata.join(pointer.trim_end()).canonicalize().ok()?;
        let expected = repository_root.join(".jj/repo");
        if !fs::symlink_metadata(&expected).ok()?.is_dir() {
            return None;
        }
        (source == expected.canonicalize().ok()?).then_some(())
    }

    validate(repository_root, worktree, check).is_some()
}

pub(crate) fn workspace_name(worktree: &Path) -> Option<String> {
    worktree
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| workspace_name_for(name).to_owned())
}

#[cfg(test)]
mod tests {
    /// Each forget failure the helpers produce gets its own counter, and the
    /// last one is kept on disk (bounded) for the dry-run report.
    #[test]
    fn a_forget_failure_is_classified_and_its_message_kept() {
        let root = tempfile::tempdir().unwrap();
        let busy = acquire(root.path(), "a test", Patience::Total(Duration::ZERO)).unwrap();
        let lock_error =
            acquire(root.path(), "a test", Patience::Total(Duration::ZERO)).unwrap_err();
        drop(busy);
        assert_eq!(
            forget_failure_counter(&lock_error),
            "jj_workspace_forget_failed_lock_busy"
        );
        let missing = run_jj_within(
            &root.path().join("no-such-directory"),
            &["--version"],
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert_eq!(
            forget_failure_counter(&missing),
            "jj_workspace_forget_failed_not_run"
        );
        assert_eq!(
            forget_failure_counter("jj workspace forget -- x failed (exit status: 1): Error: boom"),
            "jj_workspace_forget_failed_jj_error"
        );
        assert_eq!(
            forget_failure_counter("jj workspace forget exceeded its 600 s command limit"),
            "jj_workspace_forget_failed_timed_out"
        );
        assert_eq!(
            forget_failure_counter("spawned JJ workspace has no agent/<slug> branch: main"),
            "jj_workspace_forget_failed_other"
        );

        record_last_forget_failure(root.path(), "session 7", &"x".repeat(10_000));
        let kept = std::fs::read_to_string(root.path().join(LAST_FORGET_FAILURE_FILE)).unwrap();
        assert!(kept.len() <= LAST_FORGET_FAILURE_MAX && kept.contains("session 7: x"));
        record_last_forget_failure(root.path(), "session 8", "jj failed");
        let kept = std::fs::read_to_string(root.path().join(LAST_FORGET_FAILURE_FILE)).unwrap();
        assert!(kept.ends_with("session 8: jj failed\n"), "{kept}");
    }

    /// A forget (run under the lifecycle lock by cleanup and retirement)
    /// must give up while a workspace add holds the lock, not queue behind it.
    #[test]
    fn a_forget_gives_up_while_a_workspace_add_holds_the_lock() {
        let root = tempfile::tempdir().unwrap();
        let _held = acquire(root.path(), "a test", Patience::Total(Duration::ZERO)).unwrap();
        let started = std::time::Instant::now();
        let error = VcsBackend::JjColocated
            .forget_workspace_within(root.path(), "gone", Duration::from_millis(200))
            .unwrap_err();
        assert!(error.contains("busy"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// An add behind a held workspace lock gives up after its bound with an
    /// error naming the lock, instead of waiting without end.
    #[test]
    fn a_workspace_add_gives_up_after_its_bound_while_the_lock_is_held() {
        let root = tempfile::tempdir().unwrap();
        let _held = acquire(root.path(), "a test", Patience::Total(Duration::ZERO)).unwrap();
        let started = std::time::Instant::now();
        let error = VcsBackend::JjColocated
            .add_workspace_within(
                root.path(),
                "new",
                &root.path().join("new"),
                "@",
                Duration::from_millis(200),
            )
            .unwrap_err();
        assert!(error.contains("jj-workspace.lock"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(JJ_ADD_LOCK_WAIT > crate::jj_op_history::ABANDON_LIMIT);
    }

    use super::*;

    #[test]
    fn backend_config_accepts_explicit_git_and_jj_and_defaults_to_auto() {
        let repository = tempfile::tempdir().unwrap();
        fs::create_dir_all(repository.path().join(".aethyme")).unwrap();
        fs::create_dir(repository.path().join(".jj")).unwrap();
        assert_eq!(
            VcsBackend::detect(repository.path()).unwrap(),
            VcsBackend::JjColocated
        );

        fs::write(
            repository.path().join(".aethyme/config.toml"),
            "[vcs]\nbackend = 'git'\n",
        )
        .unwrap();
        assert_eq!(
            VcsBackend::detect(repository.path()).unwrap(),
            VcsBackend::GitOnly
        );

        fs::write(
            repository.path().join(".aethyme/config.toml"),
            "[vcs]\nbackend = 'jj'\n",
        )
        .unwrap();
        assert_eq!(
            VcsBackend::detect(repository.path()).unwrap(),
            VcsBackend::JjColocated
        );
    }

    #[test]
    fn shared_workspace_metadata_requires_exact_layout_and_store() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("repo");
        let checkout = fixture.path().join("checkout");
        let metadata = checkout.join(".jj");
        let working_copy = metadata.join("working_copy");
        fs::create_dir_all(root.join(".jj/repo")).unwrap();
        fs::create_dir_all(&working_copy).unwrap();
        fs::write(metadata.join(".gitignore"), "/*\n").unwrap();
        fs::write(metadata.join("repo"), "../../repo/.jj/repo/").unwrap();
        fs::write(working_copy.join("type"), "local").unwrap();
        fs::write(working_copy.join("checkout"), []).unwrap();
        fs::write(working_copy.join("tree_state"), []).unwrap();
        assert!(is_shared_workspace_metadata(&root, &checkout));

        fs::write(working_copy.join("notes"), "preserve me").unwrap();
        assert!(!is_shared_workspace_metadata(&root, &checkout));
        fs::remove_file(working_copy.join("notes")).unwrap();

        let other_store = fixture.path().join("other-store");
        fs::create_dir(&other_store).unwrap();
        fs::write(metadata.join("repo"), "../../other-store").unwrap();
        assert!(!is_shared_workspace_metadata(&root, &checkout));

        fs::remove_file(metadata.join("repo")).unwrap();
        fs::create_dir(metadata.join("repo")).unwrap();
        assert!(!is_shared_workspace_metadata(&root, &checkout));
    }

    /// An interrupted removal leaves any subset of the generated entries.
    /// What JJ did not generate, or another store, is still preserved.
    #[test]
    fn workspace_residue_accepts_only_what_is_left_of_the_generated_layout() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("repo");
        let checkout = fixture.path().join("checkout");
        let metadata = checkout.join(".jj");
        fs::create_dir_all(root.join(".jj/repo")).unwrap();
        fs::create_dir_all(metadata.join("working_copy")).unwrap();
        fs::write(metadata.join("working_copy/type"), "local").unwrap();
        assert!(is_shared_workspace_residue(&root, &checkout));
        assert!(!is_shared_workspace_metadata(&root, &checkout));

        fs::write(metadata.join("notes"), "preserve me").unwrap();
        assert!(!is_shared_workspace_residue(&root, &checkout));
        fs::remove_file(metadata.join("notes")).unwrap();

        fs::create_dir(fixture.path().join("other-store")).unwrap();
        fs::write(metadata.join("repo"), "../../other-store").unwrap();
        assert!(!is_shared_workspace_residue(&root, &checkout));
        fs::write(metadata.join("repo"), "../../repo/.jj/repo").unwrap();
        assert!(is_shared_workspace_residue(&root, &checkout));
    }

    /// JJ names the main checkout's workspace `default`. A session with that
    /// slug needs another name, and must never forget the main workspace.
    #[test]
    fn a_session_named_default_never_names_the_main_workspace() {
        assert_eq!(
            session_workspace_name("agent/default").unwrap(),
            "default.session"
        );
        assert_eq!(
            workspace_name(Path::new("/worktrees/default")).as_deref(),
            Some("default.session")
        );
        assert_eq!(session_workspace_name("agent/fix-it").unwrap(), "fix-it");
    }

    #[test]
    fn structured_conflict_path_output_preserves_spaces_and_deduplicates() {
        assert_eq!(
            parse_conflicted_file_paths_json(
                r#"["src/lib.rs", "docs/user guide.md", "src/lib.rs"]"#
            )
            .unwrap(),
            ["docs/user guide.md", "src/lib.rs"]
        );
        assert!(parse_conflicted_file_paths_json("not json").is_err());
    }

    #[test]
    fn colocation_status_parser_rejects_non_colocated_and_unknown_output() {
        assert!(colocation_status_is_enabled(
            "Workspace is currently colocated with Git."
        ));
        assert!(!colocation_status_is_enabled(
            "Workspace is currently not colocated with Git."
        ));
        assert!(!colocation_status_is_enabled("unexpected JJ output"));
    }
}

#[cfg(test)]
mod jj_program_tests {
    use super::resolve_jj_program;
    use std::path::{Path, PathBuf};

    fn install(directory: &Path, mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::create_dir_all(directory).unwrap();
        let program = directory.join("jj");
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(mode)).unwrap();
        program
    }

    /// `jj` on `PATH` wins and is still spawned by name; without one the
    /// first installed fallback is used; a non-executable file is skipped;
    /// with nothing installed the name is kept so the spawn fails as before.
    #[test]
    fn jj_falls_back_to_its_usual_install_locations_only_when_not_on_path() {
        let root = tempfile::tempdir().unwrap();
        let on_path = root.path().join("path");
        let homebrew = install(&root.path().join("homebrew"), 0o755);
        let unrunnable = install(&root.path().join("unrunnable"), 0o644);
        let missing = root.path().join("missing/jj");
        let fallbacks = [
            missing.to_str().unwrap(),
            unrunnable.to_str().unwrap(),
            homebrew.to_str().unwrap(),
        ];
        let empty_path = std::env::join_paths([root.path().join("empty")]).unwrap();
        assert_eq!(
            resolve_jj_program(Some(&empty_path), &fallbacks),
            homebrew,
            "not on PATH: the installed fallback"
        );
        assert_eq!(resolve_jj_program(None, &fallbacks), homebrew);
        install(&on_path, 0o755);
        let path = std::env::join_paths([root.path().join("empty"), on_path]).unwrap();
        assert_eq!(
            resolve_jj_program(Some(&path), &fallbacks),
            PathBuf::from("jj")
        );
        assert_eq!(
            resolve_jj_program(Some(&empty_path), &fallbacks[..2]),
            PathBuf::from("jj"),
            "nothing installed: spawned by name, failing as before"
        );
    }
}
