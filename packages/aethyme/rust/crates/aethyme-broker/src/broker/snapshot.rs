//! Checkout snapshots: the one safety net before a checkout is removed.
//!
//! A snapshot is one ref, `refs/aethyme/snapshots/<session-id>`, pointing at
//! an envelope commit **E**. Everything a checkout holds that Git does not
//! already name is reachable from E, in the shape `git stash apply --index`
//! accepts:
//!
//! * **H**, the checkout's HEAD (a detached HEAD works the same way; an
//!   unborn HEAD gets an empty-tree root commit).
//! * **I**, the index: a commit of `write-tree` over a copy of the real
//!   index, parent H. With unmerged entries I carries H's tree and the raw
//!   index is stored in the envelope's `git-state/` instead.
//! * **U**, the untracked, non-ignored files: a parentless commit built in an
//!   empty private index. Skipped when there are none. Ignored files are
//!   never listed or read.
//! * **W**, the stash-shaped working-tree commit: the tracked working state,
//!   parents `[H, I, U?]`.
//! * **E**, the envelope: parents `[W, pins...]` (the commits only this
//!   checkout names, chained in octopus commits of at most 64 parents), tree
//!   `git-state/` (operation markers, rebase todo, the raw index when
//!   unmerged, `logs/HEAD`), and a message recording `working_tree_hash`,
//!   branch, close reason, creation time and the detached/unborn flags.
//!
//! Every Git child, `commit-tree` included, runs through the deadline-aware
//! runners of `crate::git`; private indexes live under
//! `<common>/aethyme-broker/indexes` and are removed on every path.
//!
//! Taking a snapshot only writes objects and one ref; it deletes nothing, and
//! a failure never blocks the caller ([`Broker::snapshot_before_removal_within`]).

use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::git::{GitError, GitRepo, SnapshotGitCall, run_snapshot_git};

/// The markers whose presence says a merge, rebase, cherry-pick, revert or
/// bisect is in progress.
const OPERATION_MARKERS: [&str; 7] = [
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "BISECT_LOG",
    "rebase-merge",
    "rebase-apply",
    "sequencer",
];

/// Namespace of the snapshot refs.
pub(crate) const SNAPSHOT_REF_PREFIX: &str = "refs/aethyme/snapshots/";
/// Untracked content above this is refused (`snapshot_too_large`).
const UNTRACKED_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Parents of one commit in the pin chain, at most.
const PINS_PER_COMMIT: usize = 64;
/// One operation-state file larger than this is not stored.
const STATE_FILE_MAX_BYTES: u64 = 8 * 1024 * 1024;
/// Operation-state files stored, at most.
const STATE_FILES_MAX: usize = 400;
/// Directory depth read inside an operation-state directory.
const STATE_DEPTH_MAX: usize = 4;
/// Largest paths named by a `snapshot_too_large` refusal.
const LARGEST_PATHS_NAMED: usize = 5;
/// Time a snapshot taken on the agent-facing `finish` path may take.
pub(crate) const FINISH_SNAPSHOT_BUDGET: Duration = Duration::from_secs(10);
/// Paths named in a refusal, at most.
const PATHS_NAMED: usize = 20;
/// Time one inline snapshot may take.
pub(crate) const SNAPSHOT_BUDGET: Duration = Duration::from_secs(120);
/// Files of an operation state kept besides [`OPERATION_MARKERS`].
const EXTRA_STATE_FILES: [&str; 3] = ["MERGE_MSG", "MERGE_MODE", "ORIG_HEAD"];
/// Files that name the commits an operation is working on.
const PIN_FILES: [&str; 8] = [
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "rebase-merge/onto",
    "rebase-merge/orig-head",
    "rebase-apply/onto",
    "rebase-apply/orig-head",
    "sequencer/head",
];

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

/// A snapshot that exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Snapshot {
    /// The envelope commit the ref points at.
    pub(crate) envelope: String,
    /// The stash-shaped commit `restore_from_snapshot` applies.
    pub(crate) worktree_commit: String,
    pub(crate) head: String,
    pub(crate) working_tree_hash: String,
    /// The existing snapshot already described this state.
    pub(crate) reused: bool,
    pub(crate) pins: usize,
    pub(crate) detached: bool,
    pub(crate) unborn: bool,
    pub(crate) unmerged: bool,
}

/// Why no snapshot was taken. Nothing was written.
#[derive(Debug)]
pub(crate) enum SnapshotError {
    /// A dirty submodule, or one whose HEAD is not on its remote.
    SubmoduleUnsaved {
        paths: Vec<String>,
    },
    /// An untracked directory holds its own Git repository: its files and
    /// commits would not be captured (a gitlink only names a commit).
    NestedRepository {
        paths: Vec<String>,
    },
    /// An index entry is assume-unchanged or skip-worktree: `add -u` skips
    /// it, so edits to it would be dropped silently.
    IndexFlags {
        paths: Vec<String>,
    },
    /// Untracked content above [`UNTRACKED_MAX_BYTES`]; the largest paths,
    /// never their contents.
    TooLarge {
        bytes: u64,
        largest: Vec<(String, u64)>,
    },
    Deadline,
    Git(String),
    Io(String),
    /// The write was refused by the environment (EPERM or EACCES, as a
    /// sandbox inherited from the agent that spawned the worker answers):
    /// nothing is wrong with the checkout, and a process in another context
    /// can take the snapshot. Still no snapshot, so still no removal.
    EnvironmentDenied(String),
    /// This process is sandboxed ([`crate::sandbox_context`]): no attempt
    /// was made.
    Sandboxed,
}

/// Whether the words of a failed Git child say the environment refused a
/// write.
fn denied_by_environment(detail: &str) -> bool {
    detail.contains("Operation not permitted")
        || detail.contains("Permission denied")
        || detail.contains("insufficient permission")
}

impl SnapshotError {
    /// A failed Git child: an environment refusal when its words say so.
    fn git_failure(detail: String) -> Self {
        if denied_by_environment(&detail) {
            Self::EnvironmentDenied(detail)
        } else {
            Self::Git(detail)
        }
    }

    /// The cause, for the counter and the record.
    pub(crate) fn cause(&self) -> &'static str {
        match self {
            Self::SubmoduleUnsaved { .. } => "submodule_unsaved",
            Self::TooLarge { .. } => "too_large",
            Self::NestedRepository { .. } => "nested_repository",
            Self::IndexFlags { .. } => "index_flags",
            Self::Deadline => "deadline",
            Self::Git(_) => "git",
            Self::Io(_) => "io",
            Self::EnvironmentDenied(_) => "environment_denied",
            Self::Sandboxed => "sandboxed",
        }
    }

    fn counter(&self) -> &'static str {
        match self {
            Self::SubmoduleUnsaved { .. } => "checkout_snapshot_failed_submodule_unsaved",
            Self::TooLarge { .. } => "checkout_snapshot_failed_too_large",
            Self::NestedRepository { .. } => "checkout_snapshot_failed_nested_repository",
            Self::IndexFlags { .. } => "checkout_snapshot_failed_index_flags",
            Self::Deadline => "checkout_snapshot_failed_deadline",
            Self::Git(_) => "checkout_snapshot_failed_git",
            Self::Io(_) => "checkout_snapshot_failed_io",
            Self::EnvironmentDenied(_) => "checkout_snapshot_failed_environment_denied",
            // Not a failure: nothing was tried.
            Self::Sandboxed => "checkout_snapshot_skipped_sandboxed",
        }
    }
}

/// Entries of `checkout_snapshot_failure_sample` kept per recorded run.
const FAILURE_SAMPLE_MAX: usize = 5;
/// Characters of a sampled failure message.
const FAILURE_SAMPLE_MESSAGE_MAX: usize = 120;

impl SnapshotError {
    /// A short message for the failure sample: no path, no id and no file
    /// name. The variants that name paths say only how many; a Git or I/O
    /// detail is reduced word by word (a word holding a path separator, a
    /// run of three or more digits or a long hexadecimal id is replaced).
    fn sample_message(&self) -> String {
        let count = |paths: &[String], what: &str| format!("{} {what}", paths.len());
        let detail = match self {
            Self::SubmoduleUnsaved { paths } => return count(paths, "submodule path(s) not saved"),
            Self::NestedRepository { paths } => {
                return count(paths, "untracked nested repository path(s)");
            }
            Self::IndexFlags { paths } => return count(paths, "flagged index path(s)"),
            Self::TooLarge { largest, .. } => {
                return format!(
                    "untracked content above the cap ({} largest named)",
                    largest.len()
                );
            }
            Self::Deadline => return "ran out of time".into(),
            Self::Sandboxed => return "sandboxed".into(),
            Self::Git(detail) | Self::Io(detail) | Self::EnvironmentDenied(detail) => detail,
        };
        let words = detail
            .split_whitespace()
            .map(|word| {
                let digits = word
                    .as_bytes()
                    .windows(3)
                    .any(|window| window.iter().all(u8::is_ascii_digit));
                let hex = word.len() >= 7 && word.bytes().all(|byte| byte.is_ascii_hexdigit());
                if word.contains('/') || word.contains('\\') {
                    "<path>"
                } else if hex || digits {
                    "<n>"
                } else {
                    word
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        words.chars().take(FAILURE_SAMPLE_MESSAGE_MAX).collect()
    }

    /// Add this failure to the run's bounded sample
    /// (`checkout_snapshot_failure_sample`: at most five `{cause, message}`
    /// entries), so a counter such as `checkout_snapshot_failed_io` comes with
    /// a cause.
    fn record_sample(&self) {
        crate::phase_telemetry::attach_bounded_sample(
            "checkout_snapshot_failure_sample",
            serde_json::json!({"cause": self.cause(), "message": self.sample_message()}),
            FAILURE_SAMPLE_MAX,
        );
    }
}

impl std::fmt::Display for SnapshotError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SubmoduleUnsaved { paths } => write!(
                formatter,
                "snapshot_submodule_unsaved: {} not saved ({})",
                if paths.len() == 1 {
                    "a submodule is"
                } else {
                    "submodules are"
                },
                paths.join(", ")
            ),
            Self::NestedRepository { paths } => write!(
                formatter,
                "snapshot_nested_repository: untracked nested Git repositories are not captured ({})",
                paths.join(", ")
            ),
            Self::IndexFlags { paths } => write!(
                formatter,
                "snapshot_index_flags: assume-unchanged or skip-worktree entries ({})",
                paths.join(", ")
            ),
            Self::TooLarge { bytes, largest } => write!(
                formatter,
                "snapshot_too_large: {bytes} bytes of untracked content (largest: {})",
                largest
                    .iter()
                    .map(|(path, size)| format!("{path} {size}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::Deadline => write!(formatter, "the snapshot ran out of time"),
            Self::Git(detail) => write!(formatter, "snapshot git failure: {detail}"),
            Self::Io(detail) => write!(formatter, "snapshot io failure: {detail}"),
            Self::EnvironmentDenied(detail) => write!(
                formatter,
                "snapshot_environment_denied: the environment refused the write ({detail}); another context can take it"
            ),
            Self::Sandboxed => write!(
                formatter,
                "sandboxed_context: this process is sandboxed and cannot write the repository's Git directory"
            ),
        }
    }
}

impl std::error::Error for SnapshotError {}

impl From<GitError> for SnapshotError {
    fn from(error: GitError) -> Self {
        match error {
            GitError::TimedOut { .. } => Self::Deadline,
            other => {
                let detail = other.to_string();
                if denied_by_environment(&detail) {
                    Self::EnvironmentDenied(detail)
                } else {
                    Self::Git(detail)
                }
            }
        }
    }
}

impl From<std::io::Error> for SnapshotError {
    fn from(error: std::io::Error) -> Self {
        // EPERM and EACCES both read as `PermissionDenied`.
        if error.kind() == std::io::ErrorKind::PermissionDenied {
            Self::EnvironmentDenied(error.to_string())
        } else {
            Self::Io(error.to_string())
        }
    }
}

/// A checkout whose Git registration is gone: its recorded head and the
/// repository's common directory stand in for what the registration held.
#[derive(Debug, Clone)]
pub(crate) struct Orphan {
    pub(crate) common_dir: PathBuf,
    pub(crate) head: String,
}

/// What a snapshot is taken of and why.
#[derive(Debug, Clone)]
pub(crate) struct SnapshotRequest {
    pub(crate) session_id: i64,
    pub(crate) close_reason: String,
    pub(crate) orphan: Option<Orphan>,
}

/// The ref of a session's snapshot.
pub(crate) fn snapshot_ref(session_id: i64) -> String {
    format!("{SNAPSHOT_REF_PREFIX}{session_id}")
}

/// Private temp files, removed (with their `.lock` siblings) on every exit.
#[derive(Default)]
struct TempFiles(RefCell<Vec<PathBuf>>);

impl TempFiles {
    fn new_path(&self, dir: &Path, stem: &str) -> PathBuf {
        let path = dir.join(format!(
            "{stem}-{}-{}.tmp",
            std::process::id(),
            NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        self.0.borrow_mut().push(path.clone());
        path
    }
}

impl Drop for TempFiles {
    fn drop(&mut self) {
        for path in self.0.borrow().iter() {
            // Best effort: a file already gone is the goal, and the sweeper
            // removes any other leftover after 24 hours.
            std::fs::remove_file(path).ok();
            let mut lock = path.as_os_str().to_owned();
            lock.push(".lock");
            std::fs::remove_file(PathBuf::from(lock)).ok();
        }
    }
}

/// The Git context of one snapshot or restore.
struct Ctx<'a> {
    folder: &'a Path,
    common: PathBuf,
    env: Vec<(&'static str, OsString)>,
    index_dir: PathBuf,
    temp: TempFiles,
}

const IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "aethyme"),
    ("GIT_AUTHOR_EMAIL", "aethyme@localhost"),
    ("GIT_COMMITTER_NAME", "aethyme"),
    ("GIT_COMMITTER_EMAIL", "aethyme@localhost"),
];

impl<'a> Ctx<'a> {
    fn new(folder: &'a Path, orphan: Option<&Orphan>) -> Result<Self, SnapshotError> {
        let (env, common) = match orphan {
            Some(orphan) => (
                vec![
                    ("GIT_DIR", orphan.common_dir.clone().into_os_string()),
                    ("GIT_WORK_TREE", folder.as_os_str().to_owned()),
                ],
                orphan.common_dir.clone(),
            ),
            None => (Vec::new(), GitRepo::discover(folder)?.git_common_dir()?),
        };
        let index_dir = common.join("aethyme-broker/indexes");
        std::fs::create_dir_all(&index_dir)?;
        Ok(Self {
            folder,
            common,
            env,
            index_dir,
            temp: TempFiles::default(),
        })
    }

    fn call(
        &self,
        args: &[&str],
        index: Option<&Path>,
        stdin: Option<&[u8]>,
        owned_group: bool,
        extra_env: &[(&str, &OsStr)],
    ) -> Result<std::process::Output, SnapshotError> {
        let mut env: Vec<(&str, &OsStr)> = self
            .env
            .iter()
            .map(|(key, value)| (*key, value.as_os_str()))
            .collect();
        env.extend_from_slice(extra_env);
        Ok(run_snapshot_git(
            &SnapshotGitCall {
                cwd: self.folder,
                env: &env,
                index,
                stdin,
                owned_group,
            },
            args,
        )?)
    }

    /// Stdout of a command that must succeed.
    fn bytes(
        &self,
        args: &[&str],
        index: Option<&Path>,
        stdin: Option<&[u8]>,
        owned_group: bool,
    ) -> Result<Vec<u8>, SnapshotError> {
        let output = self.call(args, index, stdin, owned_group, &[])?;
        if !output.status.success() {
            return Err(SnapshotError::git_failure(format!(
                "git {} failed: {}",
                args.first().copied().unwrap_or(""),
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(output.stdout)
    }

    fn text(&self, args: &[&str], index: Option<&Path>) -> Result<String, SnapshotError> {
        Ok(
            String::from_utf8_lossy(&self.bytes(args, index, None, false)?)
                .trim()
                .to_string(),
        )
    }

    /// Raw stdout when the command succeeds, `None` when it exits non-zero.
    fn probe_bytes(&self, args: &[&str]) -> Result<Option<Vec<u8>>, SnapshotError> {
        let output = self.call(args, None, None, false, &[])?;
        Ok(output.status.success().then_some(output.stdout))
    }

    /// `Some(stdout)` when the command succeeds, `None` when it exits
    /// non-zero (the expected answer of `rev-parse --verify`).
    fn probe(&self, args: &[&str]) -> Result<Option<String>, SnapshotError> {
        let output = self.call(args, None, None, false, &[])?;
        Ok(output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string()))
    }

    fn private_index(&self, stem: &str) -> PathBuf {
        self.temp.new_path(&self.index_dir, stem)
    }

    fn commit(&self, tree: &str, parents: &[&str], message: &str) -> Result<String, SnapshotError> {
        let mut args = vec!["commit-tree", tree, "--no-gpg-sign"];
        for parent in parents {
            args.push("-p");
            args.push(parent);
        }
        args.extend(["-m", message]);
        let env: Vec<(&str, &OsStr)> = IDENTITY
            .iter()
            .map(|(key, value)| (*key, OsStr::new(*value)))
            .collect();
        let output = self.call(&args, None, None, false, &env)?;
        if !output.status.success() {
            return Err(SnapshotError::git_failure(format!(
                "git commit-tree failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    fn empty_tree(&self) -> Result<String, SnapshotError> {
        Ok(String::from_utf8_lossy(&self.bytes(
            &["hash-object", "-t", "tree", "-w", "--stdin"],
            None,
            Some(b""),
            false,
        )?)
        .trim()
        .to_string())
    }
}

#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(OsStr::from_bytes(bytes))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

fn is_object_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64)
        && text.bytes().all(|byte| byte.is_ascii_hexdigit())
        && text.bytes().any(|byte| byte != b'0')
}

/// The envelope message's `key: value` fields.
fn message_field(message: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}: ");
    message
        .lines()
        .find_map(|line| line.strip_prefix(prefix.as_str()))
        .map(|value| value.trim().to_string())
}

/// Submodule name by path, from the checkout's `.gitmodules` (parsed by Git,
/// run in the superproject).
fn submodule_names(
    ctx: &Ctx<'_>,
) -> Result<std::collections::BTreeMap<String, String>, SnapshotError> {
    let mut names = std::collections::BTreeMap::new();
    if !ctx.folder.join(".gitmodules").is_file() {
        return Ok(names);
    }
    let output = ctx.call(
        &[
            "config",
            "--file",
            ".gitmodules",
            "--null",
            "--get-regexp",
            r"^submodule\..*\.path$",
        ],
        None,
        None,
        false,
        &[],
    )?;
    for record in output.stdout.split(|byte| *byte == 0) {
        let text = String::from_utf8_lossy(record);
        if let Some((key, value)) = text.split_once('\n')
            && let Some(name) = key
                .strip_prefix("submodule.")
                .and_then(|rest| rest.strip_suffix(".path"))
        {
            names.insert(value.to_string(), name.to_string());
        }
    }
    Ok(names)
}

/// The Git directory of a checked-out submodule, only when it is a real
/// directory under `<common>/modules/` that the submodule's `.git` file names.
/// Anything else is not trusted: no Git runs inside it.
fn trusted_submodule_git_dir(ctx: &Ctx<'_>, sub: &Path, name: Option<&String>) -> Option<PathBuf> {
    let name = name?;
    if !Path::new(name)
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return None;
    }
    let git_dir = ctx.common.join("modules").join(name);
    let metadata = std::fs::symlink_metadata(&git_dir).ok()?;
    if !metadata.is_dir() {
        return None;
    }
    let pointer = sub.join(".git");
    if !std::fs::symlink_metadata(&pointer).ok()?.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(&pointer).ok()?;
    let target = text.trim().strip_prefix("gitdir:")?.trim();
    let target = sub.join(target);
    (target.canonicalize().ok()? == git_dir.canonicalize().ok()?).then_some(git_dir)
}

/// A submodule whose work lives only in the checkout. Judged from the
/// superproject (`--git-dir` under `<common>/modules/`, `--work-tree` the
/// submodule folder); Git never runs with a nested repository's own `.git`.
fn unsaved_submodules(ctx: &Ctx<'_>, stage_listing: &[u8]) -> Result<Vec<String>, SnapshotError> {
    let mut unsaved = Vec::new();
    let mut names = None;
    for entry in stage_listing
        .split(|byte| *byte == 0)
        .filter(|e| !e.is_empty())
    {
        // `<mode> <oid> <stage>\t<path>`
        let Some(tab) = entry.iter().position(|byte| *byte == b'\t') else {
            continue;
        };
        let meta = String::from_utf8_lossy(&entry[..tab]).into_owned();
        let mut fields = meta.split_whitespace();
        let (Some("160000"), Some(recorded)) = (fields.next(), fields.next()) else {
            continue;
        };
        let relative = path_from_bytes(&entry[tab + 1..]);
        let sub = ctx.folder.join(&relative);
        if std::fs::symlink_metadata(sub.join(".git")).is_err() {
            // Not checked out: nothing of it lives here.
            continue;
        }
        if names.is_none() {
            names = Some(submodule_names(ctx)?);
        }
        let name = names
            .as_ref()
            .and_then(|names| names.get(&relative.display().to_string()));
        let Some(git_dir) = trusted_submodule_git_dir(ctx, &sub, name) else {
            unsaved.push(relative.display().to_string());
            continue;
        };
        let (git_dir_arg, work_tree_arg) = (
            git_dir.to_string_lossy().into_owned(),
            sub.to_string_lossy().into_owned(),
        );
        let call = |args: &[&str]| {
            let mut full = vec![
                "--git-dir",
                git_dir_arg.as_str(),
                "--work-tree",
                work_tree_arg.as_str(),
            ];
            full.extend_from_slice(args);
            ctx.call(&full, None, None, true, &[])
        };
        let status = call(&["status", "--porcelain"])?;
        if !status.status.success() || !status.stdout.is_empty() {
            unsaved.push(relative.display().to_string());
            continue;
        }
        let head = call(&["rev-parse", "--verify", "HEAD"])?;
        let head = String::from_utf8_lossy(&head.stdout).trim().to_string();
        if head == recorded {
            // A gitlink at its checked-out commit holds nothing more.
            continue;
        }
        let remotes = call(&["branch", "-r", "--contains", &head])?;
        if !remotes.status.success() || remotes.stdout.iter().all(u8::is_ascii_whitespace) {
            unsaved.push(relative.display().to_string());
        }
    }
    Ok(unsaved)
}

/// Index entries Git treats as unchanged without looking (`ls-files -v`:
/// a lowercase tag is assume-unchanged, `S` is skip-worktree).
fn flagged_index_entries(listing: &[u8]) -> Vec<String> {
    listing
        .split(|byte| *byte == 0)
        .filter(|entry| entry.len() > 2)
        .filter(|entry| entry[0].is_ascii_lowercase() || entry[0] == b'S')
        .map(|entry| path_from_bytes(&entry[2..]).display().to_string())
        .collect()
}

/// The commits only this checkout names, existing and distinct, without H.
fn collect_pins(ctx: &Ctx<'_>, git_dir: &Path, head: &str) -> Result<Vec<String>, SnapshotError> {
    let mut candidates = std::collections::BTreeSet::new();
    if let Ok(reflog) = std::fs::read_to_string(git_dir.join("logs/HEAD")) {
        for line in reflog.lines() {
            candidates.extend(line.split_whitespace().take(2).map(str::to_string));
        }
    }
    for name in ["HEAD", "ORIG_HEAD"] {
        if let Some(commit) = ctx.probe(&[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{name}^{{commit}}"),
        ])? {
            candidates.insert(commit);
        }
    }
    let per_worktree = ctx.text(
        &[
            "for-each-ref",
            "--format=%(objectname)",
            "refs/bisect/",
            "refs/worktree/",
            "refs/rewritten/",
        ],
        None,
    )?;
    candidates.extend(per_worktree.lines().map(|line| line.trim().to_string()));
    for name in ["BISECT_LOG", "BISECT_START"] {
        if let Ok(text) = std::fs::read_to_string(git_dir.join(name)) {
            candidates.extend(text.split_whitespace().map(str::to_string));
        }
    }
    for name in PIN_FILES {
        if let Ok(text) = std::fs::read_to_string(git_dir.join(name)) {
            candidates.extend(text.split_whitespace().take(1).map(str::to_string));
        }
    }
    candidates.retain(|id| is_object_id(id) && id != head);
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let input = candidates.iter().fold(String::new(), |mut text, id| {
        text.push_str(id);
        text.push('\n');
        text
    });
    let typed = ctx.bytes(
        &["cat-file", "--batch-check=%(objectname) %(objecttype)"],
        None,
        Some(input.as_bytes()),
        false,
    )?;
    Ok(String::from_utf8_lossy(&typed)
        .lines()
        .filter_map(|line| line.strip_suffix(" commit"))
        .map(str::to_string)
        .collect())
}

/// Operation-state files to store: `(path inside git-state/, file)`.
fn collect_state_files(git_dir: &Path, unmerged: bool) -> Vec<(String, PathBuf)> {
    fn walk(base: &Path, relative: &str, depth: usize, out: &mut Vec<(String, PathBuf)>) {
        if out.len() >= STATE_FILES_MAX {
            return;
        }
        let path = base.join(relative);
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            return;
        };
        if metadata.is_file() {
            if metadata.len() <= STATE_FILE_MAX_BYTES {
                out.push((relative.to_string(), path));
            }
        } else if metadata.is_dir() && depth < STATE_DEPTH_MAX {
            let Ok(entries) = std::fs::read_dir(&path) else {
                return;
            };
            let mut names = entries
                .filter_map(Result::ok)
                .filter_map(|entry| entry.file_name().into_string().ok())
                .collect::<Vec<_>>();
            names.sort();
            for name in names {
                walk(base, &format!("{relative}/{name}"), depth + 1, out);
            }
        }
    }
    let mut files = Vec::new();
    for name in OPERATION_MARKERS
        .iter()
        .chain(EXTRA_STATE_FILES.iter())
        .copied()
        .chain(std::iter::once("logs/HEAD"))
    {
        walk(git_dir, name, 0, &mut files);
    }
    if unmerged {
        walk(git_dir, "index", 0, &mut files);
    }
    files
}

/// The `git-state/` tree of the envelope.
fn state_tree(ctx: &Ctx<'_>, files: &[(String, PathBuf)]) -> Result<String, SnapshotError> {
    if files.is_empty() {
        return ctx.empty_tree();
    }
    let mut paths = Vec::new();
    for (_, path) in files {
        let text = path.to_string_lossy();
        if text.contains('\n') {
            continue;
        }
        paths.extend_from_slice(text.as_bytes());
        paths.push(b'\n');
    }
    let oids = ctx.bytes(
        &["hash-object", "-w", "--no-filters", "--stdin-paths"],
        None,
        Some(&paths),
        false,
    )?;
    let oids = String::from_utf8_lossy(&oids);
    let mut index_info = String::new();
    let kept = files
        .iter()
        .filter(|(_, path)| !path.to_string_lossy().contains('\n'));
    for ((relative, _), oid) in kept.zip(oids.lines()) {
        index_info.push_str(&format!("100644 {oid}\tgit-state/{relative}\n"));
    }
    let index = ctx.private_index("snapshot-state");
    ctx.bytes(
        &["update-index", "--add", "--index-info"],
        Some(&index),
        Some(index_info.as_bytes()),
        false,
    )?;
    ctx.text(&["write-tree"], Some(&index))
}

/// Chain `pins` into octopus commits of at most [`PINS_PER_COMMIT`] parents
/// and return the parents E takes besides W.
fn pin_parents(ctx: &Ctx<'_>, pins: &[String]) -> Result<Vec<String>, SnapshotError> {
    if pins.len() < PINS_PER_COMMIT {
        return Ok(pins.to_vec());
    }
    let empty = ctx.empty_tree()?;
    let mut chain: Option<String> = None;
    for group in pins.chunks(PINS_PER_COMMIT - 1) {
        let mut parents: Vec<&str> = chain.iter().map(String::as_str).collect();
        parents.extend(group.iter().map(String::as_str));
        chain = Some(ctx.commit(&empty, &parents, "aethyme snapshot pins")?);
    }
    Ok(chain.into_iter().collect())
}

/// What `working_state_of` measured: the checkout's real-index tree (`None`
/// for an unmerged index, which has no tree) and the full `working_tree_hash`.
struct WorkingState {
    index_tree: Option<String>,
    /// `ls-files --stage -z` of the copy before it is refreshed: what an
    /// unmerged index is compared by.
    stage: Vec<u8>,
    full_tree: String,
}

/// The `working_tree_hash` of `folder`: exactly the value `snapshot_checkout_at`
/// records, computed by the same helpers (`working_state_index`,
/// `working_state_trees`) so the two cannot drift apart. The tracked set is
/// the checkout's index (staged deletions and force-added ignored files
/// included), not HEAD's, which is why this is NOT the tree
/// `GitRepo::working_tree_hash` names when the index differs from HEAD for
/// ignored paths. Assume-unchanged and skip-worktree entries refuse
/// (`SnapshotError::IndexFlags`) and so do unsaved submodules
/// (`SnapshotError::SubmoduleUnsaved`), as the snapshot does.
pub(super) fn working_tree_hash_of(folder: &Path) -> Result<String, SnapshotError> {
    Ok(working_state_of(folder)?.full_tree)
}

/// Whether `folder` is still the state the snapshot `envelope` holds: the
/// same full tree as `recorded_hash`, and the same staged content. The full
/// tree alone cannot see staged content that the working file no longer shows
/// (a blob staged and then edited back), which a removal would lose, so the
/// real index's tree is also compared with the tree of the snapshot's index
/// commit. An unmerged index has no tree: its stage listing is compared with
/// that of the index the snapshot stored (`git-state/index`).
pub(super) fn checkout_matches_snapshot(
    folder: &Path,
    envelope: &str,
    recorded_hash: &str,
) -> Result<bool, SnapshotError> {
    let state = working_state_of(folder)?;
    if state.full_tree != recorded_hash {
        return Ok(false);
    }
    let ctx = Ctx::new(folder, None)?;
    let Some(index_tree) = state.index_tree else {
        let _span = crate::phase_telemetry::span("checkout_snapshot_hash_stored_index");
        let stored = ctx.private_index("snapshot-stored");
        let Some(blob) =
            ctx.probe_bytes(&["cat-file", "blob", &format!("{envelope}:git-state/index")])?
        else {
            return Ok(false);
        };
        std::fs::write(&stored, blob)?;
        let held = ctx.bytes(&["ls-files", "--stage", "-z"], Some(&stored), None, true)?;
        return Ok(held == state.stage);
    };
    let Some(work) = ctx.probe(&["rev-parse", "--verify", "--quiet", &format!("{envelope}^1")])?
    else {
        return Ok(false);
    };
    let held = ctx.probe(&[
        "rev-parse",
        "--verify",
        "--quiet",
        &format!("{work}^2^{{tree}}"),
    ])?;
    Ok(held.as_deref() == Some(index_tree.as_str()))
}

fn working_state_of(folder: &Path) -> Result<WorkingState, SnapshotError> {
    let _span = crate::phase_telemetry::span("checkout_snapshot_hash");
    let ctx = Ctx::new(folder, None)?;
    let born = ctx
        .probe(&["rev-parse", "--verify", "--quiet", "HEAD^{tree}"])?
        .is_some();
    let real_index = crate::git::checked_worktree_git_dir(folder)?.map(|dir| dir.join("index"));
    let index = working_state_index(&ctx, real_index.as_deref(), born.then_some("HEAD"))?;
    // Every check runs against the private copy, the one `add -u` refreshes,
    // so nothing can change between a check and the copy.
    let flagged =
        flagged_index_entries(&ctx.bytes(&["ls-files", "-v", "-z"], Some(&index), None, true)?);
    if !flagged.is_empty() {
        return Err(SnapshotError::IndexFlags {
            paths: flagged.into_iter().take(PATHS_NAMED).collect(),
        });
    }
    let stage = ctx.bytes(&["ls-files", "--stage", "-z"], Some(&index), None, true)?;
    let unsaved = unsaved_submodules(&ctx, &stage)?;
    if !unsaved.is_empty() {
        return Err(SnapshotError::SubmoduleUnsaved { paths: unsaved });
    }
    let unmerged = !ctx
        .bytes(&["ls-files", "-u", "-z"], Some(&index), None, true)?
        .is_empty();
    let index_tree = if unmerged {
        None
    } else {
        Some(ctx.text(&["write-tree"], Some(&index))?)
    };
    let pathspecs = {
        let _span = crate::phase_telemetry::span("checkout_snapshot_hash_untracked_list");
        let listed = ctx.bytes(
            &["ls-files", "--others", "--exclude-standard", "-z"],
            Some(&index),
            None,
            true,
        )?;
        crate::git::untracked_hash_pathspecs(&listed)?
    };
    let (_, full_tree) = working_state_trees(&ctx, &index, &pathspecs, |_| Ok(()))?;
    Ok(WorkingState {
        index_tree,
        stage,
        full_tree,
    })
}

/// The private index both the snapshot's full tree and `working_tree_hash_of`
/// start from: a copy of the checkout's real index (its tracked set, newly
/// staged files included), or `base`'s tree when there is no index file.
fn working_state_index(
    ctx: &Ctx<'_>,
    real: Option<&Path>,
    base: Option<&str>,
) -> Result<PathBuf, SnapshotError> {
    let _span = crate::phase_telemetry::span("checkout_snapshot_hash_index_copy");
    let index = ctx.private_index("snapshot-tree");
    match real {
        Some(real) if real.is_file() => copy_index_for_refresh(ctx, real, &index)?,
        _ => {
            if let Some(base) = base {
                ctx.bytes(&["read-tree", base], Some(&index), None, true)?;
            }
        }
    }
    Ok(index)
}

/// Refresh `index` with `add -u`, hand the tracked tree to `with_tracked`
/// (the snapshot commits it as W), then add the untracked files and return
/// `(with_tracked's value, full tree)`. The single definition of the
/// `working_tree_hash`.
fn working_state_trees<T>(
    ctx: &Ctx<'_>,
    index: &Path,
    pathspecs: &[u8],
    with_tracked: impl FnOnce(&str) -> Result<T, SnapshotError>,
) -> Result<(T, String), SnapshotError> {
    {
        let _span = crate::phase_telemetry::span("checkout_snapshot_hash_refresh");
        // With nothing tracked there is nothing to update, and `add -u -- .`
        // then exits 128 (pathspec '.' did not match any file known to git).
        let tracked = ctx.bytes(&["ls-files", "-z"], Some(index), None, true)?;
        if !tracked.is_empty() {
            ctx.bytes(&["add", "-u", "--", "."], Some(index), None, true)?;
        }
    }
    let tracked_tree = ctx.text(&["write-tree"], Some(index))?;
    let value = with_tracked(&tracked_tree)?;
    let full = if pathspecs.is_empty() {
        tracked_tree
    } else {
        let _span = crate::phase_telemetry::span("checkout_snapshot_hash_untracked");
        let file = ctx.private_index("snapshot-pathspec");
        std::fs::write(&file, pathspecs)?;
        add_pathspecs(ctx, index, &file)?;
        ctx.text(&["write-tree"], Some(index))?
    };
    Ok((value, full))
}

fn describe_existing(
    ctx: &Ctx<'_>,
    envelope: &str,
) -> Result<Option<(Snapshot, String)>, SnapshotError> {
    let Some(message) = ctx.probe(&["log", "-1", "--format=%B", envelope])? else {
        return Ok(None);
    };
    let (Some(head), Some(hash)) = (
        message_field(&message, "head"),
        message_field(&message, "working_tree_hash"),
    ) else {
        return Ok(None);
    };
    let Some(worktree_commit) = ctx.probe(&["rev-parse", "--verify", &format!("{envelope}^1")])?
    else {
        return Ok(None);
    };
    let flags = message_field(&message, "flags").unwrap_or_default();
    Ok(Some((
        Snapshot {
            envelope: envelope.to_string(),
            worktree_commit,
            head,
            working_tree_hash: hash,
            reused: true,
            pins: 0,
            detached: flags.contains("detached"),
            unborn: flags.contains("unborn"),
            unmerged: flags.contains("unmerged"),
        },
        message,
    )))
}

/// Whether the snapshot holds more than its HEAD commit: unmerged entries,
/// untracked files (U), or an index or working tree that differs from H's
/// tree. A removal of such a checkout loses its edits from sight unless the
/// snapshot is restored on reuse.
pub(super) fn holds_more_than_head(
    folder: &Path,
    snapshot: &Snapshot,
) -> Result<bool, SnapshotError> {
    if snapshot.unmerged {
        return Ok(true);
    }
    let ctx = Ctx::new(folder, None)?;
    let tree_of =
        |commit: &str| ctx.probe(&["rev-parse", "--verify", &format!("{commit}^{{tree}}")]);
    let head_tree = tree_of(&snapshot.head)?;
    let work = snapshot.worktree_commit.as_str();
    if tree_of(work)? != head_tree || tree_of(&format!("{work}^2"))? != head_tree {
        return Ok(true);
    }
    Ok(ctx
        .probe(&["rev-parse", "--verify", "--quiet", &format!("{work}^3")])?
        .is_some())
}

/// The HEAD commit the snapshot of `session_id` records, and whether it is
/// the empty root of an unborn HEAD, read from the repository `folder`
/// belongs to.
pub(super) fn snapshot_head_of(folder: &Path, session_id: i64) -> Option<(String, bool)> {
    let ctx = Ctx::new(folder, None).ok()?;
    let envelope = ctx
        .probe(&[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{}^{{commit}}", snapshot_ref(session_id)),
        ])
        .ok()??;
    let snapshot = describe_existing(&ctx, &envelope).ok()??.0;
    Some((snapshot.head, snapshot.unborn))
}

/// Take (or reuse) the snapshot of `folder`. Writes objects and one ref,
/// nothing else; a failure leaves no ref and no private index.
pub(crate) fn snapshot_checkout_at(
    folder: &Path,
    request: &SnapshotRequest,
    deadline: Instant,
) -> Result<Snapshot, SnapshotError> {
    let _deadline = crate::git::limit_git_until(deadline);
    let _span = crate::phase_telemetry::span("checkout_snapshot");
    let ctx = Ctx::new(folder, request.orphan.as_ref())?;
    let orphan = request.orphan.is_some();
    let ref_name = snapshot_ref(request.session_id);

    // HEAD, and whether it is born or detached.
    let (head, unborn) = match &request.orphan {
        Some(orphan) => (Some(orphan.head.clone()), false),
        None => (
            ctx.probe(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])?,
            false,
        ),
    };
    let unborn = unborn || head.is_none();
    let (branch, detached) = if orphan {
        (None, false)
    } else {
        match ctx.probe(&["symbolic-ref", "--quiet", "--short", "HEAD"])? {
            Some(branch) => (Some(branch), false),
            None => (None, !unborn),
        }
    };
    let git_dir = if orphan {
        None
    } else {
        crate::git::checked_worktree_git_dir(folder)?
    };

    // An existing snapshot of the same state is reused.
    let existing = ctx.probe(&[
        "rev-parse",
        "--verify",
        "--quiet",
        &format!("{ref_name}^{{commit}}"),
    ])?;
    if let (Some(old), Some(head), false, false) = (&existing, &head, unborn, orphan)
        && let Some((mut snapshot, _)) = describe_existing(&ctx, old)?
        && snapshot.head == *head
        && checkout_matches_snapshot(folder, &snapshot.envelope, &snapshot.working_tree_hash)?
    {
        crate::phase_telemetry::add("checkout_snapshot_reused", Duration::ZERO);
        snapshot.reused = true;
        return Ok(snapshot);
    }

    // The base every commit hangs from.
    let (head, h_tree) = match head {
        Some(head) => {
            let tree = ctx.text(&["rev-parse", &format!("{head}^{{tree}}")], None)?;
            (head, tree)
        }
        None => {
            let empty = ctx.empty_tree()?;
            let root = ctx.commit(&empty, &[], "aethyme snapshot: unborn HEAD base")?;
            (root, empty)
        }
    };

    // An orphan has no registration, hence no index of its own: its HEAD
    // tree stands in for the listing index.
    let listing_index = if orphan {
        let index = ctx.private_index("snapshot-base");
        ctx.bytes(&["read-tree", &head], Some(&index), None, true)?;
        Some(index)
    } else {
        None
    };
    let listing = listing_index.as_deref();

    // Index flags first: `add -u` skips these entries, so their edits would
    // be dropped without a word.
    let flagged =
        flagged_index_entries(&ctx.bytes(&["ls-files", "-v", "-z"], listing, None, true)?);
    if !flagged.is_empty() {
        return Err(SnapshotError::IndexFlags {
            paths: flagged.into_iter().take(PATHS_NAMED).collect(),
        });
    }

    // Submodules next: a refusal must cost nothing.
    let stage = ctx.bytes(&["ls-files", "--stage", "-z"], listing, None, true)?;
    let unsaved = unsaved_submodules(&ctx, &stage)?;
    if !unsaved.is_empty() {
        return Err(SnapshotError::SubmoduleUnsaved { paths: unsaved });
    }

    let real_index = git_dir.as_ref().map(|dir| dir.join("index"));

    // I: the index.
    let (index_commit, unmerged) = {
        let _span = crate::phase_telemetry::span("checkout_snapshot_index");
        let unmerged = !orphan
            && !ctx
                .bytes(&["ls-files", "-u", "-z"], None, None, true)?
                .is_empty();
        let tree = match &real_index {
            Some(real) if !unmerged && real.is_file() => {
                let copy = ctx.private_index("snapshot-index");
                std::fs::copy(real, &copy)?;
                ctx.text(&["write-tree"], Some(&copy))?
            }
            _ => h_tree.clone(),
        };
        let commit = ctx.commit(&tree, &[&head], "aethyme snapshot: index")?;
        (commit, unmerged)
    };

    // U: the untracked, non-ignored files.
    let (untracked_commit, pathspecs) = {
        let _span = crate::phase_telemetry::span("checkout_snapshot_untracked");
        let listed = ctx.bytes(
            &["ls-files", "--others", "--exclude-standard", "-z"],
            listing,
            None,
            true,
        )?;
        let pathspecs = crate::git::untracked_hash_pathspecs(&listed)?;
        // `ls-files --others` names an untracked nested repository as a
        // directory, and `add -A` would record only a gitlink: its files and
        // commits would be lost. Looked at by name only, never entered.
        let nested = pathspecs
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
            .map(path_from_bytes)
            .filter(|relative| {
                let folder = ctx.folder.join(relative);
                std::fs::symlink_metadata(&folder).is_ok_and(|meta| meta.is_dir())
                    && std::fs::symlink_metadata(folder.join(".git")).is_ok()
            })
            .map(|relative| relative.display().to_string())
            .take(PATHS_NAMED)
            .collect::<Vec<_>>();
        if !nested.is_empty() {
            return Err(SnapshotError::NestedRepository { paths: nested });
        }
        let mut total = 0_u64;
        let mut sizes: Vec<(u64, String)> = Vec::new();
        for path in pathspecs.split(|byte| *byte == 0).filter(|p| !p.is_empty()) {
            let relative = path_from_bytes(path);
            if let Ok(metadata) = std::fs::symlink_metadata(folder.join(&relative))
                && metadata.is_file()
            {
                total = total.saturating_add(metadata.len());
                sizes.push((metadata.len(), relative.display().to_string()));
            }
        }
        if total > UNTRACKED_MAX_BYTES {
            sizes.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            return Err(SnapshotError::TooLarge {
                bytes: total,
                largest: sizes
                    .into_iter()
                    .take(LARGEST_PATHS_NAMED)
                    .map(|(size, path)| (path, size))
                    .collect(),
            });
        }
        let commit = if pathspecs.is_empty() {
            None
        } else {
            let index = ctx.private_index("snapshot-untracked");
            let file = ctx.private_index("snapshot-pathspec");
            std::fs::write(&file, &pathspecs)?;
            add_pathspecs(&ctx, &index, &file)?;
            let tree = ctx.text(&["write-tree"], Some(&index))?;
            Some(ctx.commit(&tree, &[], "aethyme snapshot: untracked files")?)
        };
        (commit, pathspecs)
    };

    // W: the tracked working state, and the full tree the hash names, built
    // by the helpers `working_tree_hash_of` uses.
    let (worktree_commit, full_tree) = {
        let _span = crate::phase_telemetry::span("checkout_snapshot_tree");
        let index = match listing_index {
            Some(index) => index,
            None => working_state_index(
                &ctx,
                real_index.as_deref(),
                (!unborn).then_some(head.as_str()),
            )?,
        };
        working_state_trees(&ctx, &index, &pathspecs, |tracked_tree| {
            let mut parents = vec![head.as_str(), index_commit.as_str()];
            if let Some(untracked) = &untracked_commit {
                parents.push(untracked);
            }
            let branch_text = branch.as_deref().unwrap_or("(no branch)");
            ctx.commit(
                tracked_tree,
                &parents,
                &format!("WIP on {branch_text}: aethyme checkout snapshot"),
            )
        })?
    };

    // E: the envelope.
    let (envelope, pins) = {
        let pins = match &git_dir {
            Some(dir) => collect_pins(&ctx, dir, &head)?,
            None => Vec::new(),
        };
        let files = git_dir
            .as_ref()
            .map(|dir| collect_state_files(dir, unmerged))
            .unwrap_or_default();
        let tree = state_tree(&ctx, &files)?;
        let chained = pin_parents(&ctx, &pins)?;
        let mut parents = vec![worktree_commit.as_str()];
        parents.extend(chained.iter().map(String::as_str));
        let mut flags = Vec::new();
        if detached {
            flags.push("detached");
        }
        if unborn {
            flags.push("unborn");
        }
        if unmerged {
            flags.push("unmerged");
        }
        if orphan {
            flags.push("orphan");
        }
        let message = format!(
            "aethyme checkout snapshot v1\n\n\
             session: {}\n\
             working_tree_hash: {full_tree}\n\
             head: {head}\n\
             branch: {}\n\
             close_reason: {}\n\
             created_at: {}\n\
             flags: {}\n\
             index_commit: {index_commit}\n\
             untracked_commit: {}\n",
            request.session_id,
            branch
                .as_deref()
                .unwrap_or(if unborn { "unborn" } else { "detached" }),
            request.close_reason.replace(['\n', '\r'], " "),
            crate::clock::epoch_ms(),
            flags.join(","),
            untracked_commit.as_deref().unwrap_or("none"),
        );
        (ctx.commit(&tree, &parents, &message)?, pins.len())
    };

    // The ref.
    {
        let _span = crate::phase_telemetry::span("checkout_snapshot_ref");
        let transaction = match &existing {
            Some(old) => format!("update {ref_name} {envelope} {old}\n"),
            None => format!("create {ref_name} {envelope}\n"),
        };
        ctx.bytes(
            &["update-ref", "--stdin"],
            None,
            Some(transaction.as_bytes()),
            false,
        )?;
    }
    crate::phase_telemetry::add("checkout_snapshot_created", Duration::ZERO);
    Ok(Snapshot {
        envelope,
        worktree_commit,
        head,
        working_tree_hash: full_tree,
        reused: false,
        pins,
        detached,
        unborn,
        unmerged,
    })
}

/// Copy the checkout's index to `copy` for `add -u` to refresh, keeping its
/// stat data valid. The copy takes the original's modification time: Git
/// judges an entry racily clean (and re-reads it) when its mtime is not older
/// than the index file's, and a copy stamped "now" would make an edit made in
/// the second the original was written pass for unchanged. When the time
/// cannot be kept, or the file system does not keep a real inode change time
/// (`filesystem_keeps_ctime_and_inode`; counted as
/// `checkout_snapshot_index_copy_fs_untrusted` and
/// `checkout_snapshot_index_copy_stat_lost`), the plain copy is stamped one
/// second after the epoch instead: every entry is then racily clean and is
/// re-read. The plain copy keeps every entry (intent-to-add and unmerged ones
/// included), which a tree read back into a fresh index would lose. A zero
/// timestamp would mean "never racy", hence not zero.
fn copy_index_for_refresh(ctx: &Ctx<'_>, real: &Path, copy: &Path) -> Result<(), SnapshotError> {
    if !index_stat_data_trusted(ctx.folder) {
        crate::phase_telemetry::add("checkout_snapshot_index_copy_fs_untrusted", Duration::ZERO);
    } else if crate::git::copy_index_with_its_timestamp(real, copy).is_ok() {
        return Ok(());
    } else {
        crate::phase_telemetry::add("checkout_snapshot_index_copy_stat_lost", Duration::ZERO);
    }
    std::fs::copy(real, copy)?;
    stamp_racy(copy, |path| std::fs::metadata(path)?.modified())
}

/// Stamp `copy` one second after the epoch and read it back through
/// `modified_of`: a stamp that reads back later would let Git trust entries it
/// must re-read, so it fails closed, as `copy_index_with_its_timestamp` does.
fn stamp_racy(
    copy: &Path,
    modified_of: impl Fn(&Path) -> std::io::Result<std::time::SystemTime>,
) -> Result<(), SnapshotError> {
    let stamp = std::time::UNIX_EPOCH + Duration::from_secs(1);
    std::fs::File::options()
        .write(true)
        .open(copy)?
        .set_modified(stamp)?;
    if modified_of(copy)? > stamp {
        return Err(SnapshotError::Io(
            "the index copy's racy timestamp was not kept".to_string(),
        ));
    }
    Ok(())
}

thread_local! {
    /// Test hook: treat the file system as untrusted on this thread.
    #[cfg(test)]
    static FORCE_UNTRUSTED_STAT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn index_stat_data_trusted(folder: &Path) -> bool {
    #[cfg(test)]
    if FORCE_UNTRUSTED_STAT.with(std::cell::Cell::get) {
        return false;
    }
    crate::git::filesystem_keeps_ctime_and_inode(folder)
}

fn add_pathspecs(ctx: &Ctx<'_>, index: &Path, pathspec_file: &Path) -> Result<(), SnapshotError> {
    let argument = format!("--pathspec-from-file={}", pathspec_file.display());
    ctx.bytes(
        &[
            "--literal-pathspecs",
            "add",
            "-A",
            &argument,
            "--pathspec-file-nul",
        ],
        Some(index),
        None,
        true,
    )?;
    Ok(())
}

/// What a restore did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RestoreReport {
    /// The checkout was not at the snapshot's HEAD: the state was applied on
    /// the new tip and cannot be verified against the recorded hash.
    pub(crate) base_moved: bool,
    /// The recomputed `working_tree_hash` equals the recorded one.
    pub(crate) verified: bool,
}

/// Why a restore did not finish. The snapshot ref is kept in every case.
#[derive(Debug)]
pub(crate) enum RestoreError {
    NoSnapshot,
    /// `snapshot_restore_conflicted`: the state did not apply cleanly.
    Conflicted {
        paths: Vec<String>,
    },
    /// `snapshot_restore_verify_failed`.
    VerifyFailed {
        expected: String,
        actual: String,
    },
    Snapshot(SnapshotError),
}

impl std::fmt::Display for RestoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoSnapshot => write!(formatter, "no snapshot to restore"),
            Self::Conflicted { paths } => write!(
                formatter,
                "snapshot_restore_conflicted: {}",
                paths.join(", ")
            ),
            Self::VerifyFailed { expected, actual } => write!(
                formatter,
                "snapshot_restore_verify_failed: expected {expected}, found {actual}"
            ),
            Self::Snapshot(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for RestoreError {}

impl From<SnapshotError> for RestoreError {
    fn from(error: SnapshotError) -> Self {
        Self::Snapshot(error)
    }
}

impl From<GitError> for RestoreError {
    fn from(error: GitError) -> Self {
        Self::Snapshot(error.into())
    }
}

/// Apply the snapshot of `session_id` to the fresh checkout `folder` with
/// `git stash apply --index`, then verify the result against the recorded
/// `working_tree_hash` (only when the checkout is at the snapshot's HEAD: a
/// moved base is applied on the new tip and reported as such).
pub(crate) fn restore_from_snapshot(
    folder: &Path,
    session_id: i64,
    deadline: Instant,
) -> Result<RestoreReport, RestoreError> {
    let _deadline = crate::git::limit_git_until(deadline);
    let _span = crate::phase_telemetry::span("checkout_snapshot_restore");
    let result = restore_inner(folder, session_id);
    crate::phase_telemetry::add(
        match &result {
            Ok(_) => "checkout_snapshot_restore_ok",
            Err(RestoreError::Conflicted { .. }) => "checkout_snapshot_restore_conflicted",
            Err(RestoreError::VerifyFailed { .. }) => "checkout_snapshot_restore_verify_failed",
            Err(_) => "checkout_snapshot_restore_failed",
        },
        Duration::ZERO,
    );
    result
}

fn restore_inner(folder: &Path, session_id: i64) -> Result<RestoreReport, RestoreError> {
    let ctx = Ctx::new(folder, None)?;
    let ref_name = snapshot_ref(session_id);
    let envelope = ctx
        .probe(&[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{ref_name}^{{commit}}"),
        ])?
        .ok_or(RestoreError::NoSnapshot)?;
    let (snapshot, _) = describe_existing(&ctx, &envelope)?.ok_or(RestoreError::NoSnapshot)?;
    let current = ctx.probe(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])?;
    let base_moved = current.as_deref() != Some(snapshot.head.as_str());
    let applied = ctx.call(
        &["stash", "apply", "--index", &snapshot.worktree_commit],
        None,
        None,
        true,
        &[],
    )?;
    if !applied.status.success() {
        let unmerged = ctx.text(&["diff", "--name-only", "--diff-filter=U"], None)?;
        let mut paths: Vec<String> = unmerged.lines().map(str::to_string).collect();
        if paths.is_empty() {
            paths.push(
                String::from_utf8_lossy(&applied.stderr)
                    .lines()
                    .next()
                    .unwrap_or("stash apply failed")
                    .to_string(),
            );
        }
        return Err(RestoreError::Conflicted { paths });
    }
    if base_moved {
        return Ok(RestoreReport {
            base_moved: true,
            verified: false,
        });
    }
    let actual = working_tree_hash_of(folder)?;
    if actual != snapshot.working_tree_hash {
        return Err(RestoreError::VerifyFailed {
            expected: snapshot.working_tree_hash,
            actual,
        });
    }
    Ok(RestoreReport {
        base_moved: false,
        verified: true,
    })
}

impl super::Broker {
    /// Snapshot the checkout `worktree` of `session`, within `deadline`.
    pub(crate) fn snapshot_checkout(
        &self,
        session: &crate::Session,
        worktree: &Path,
        deadline: Instant,
    ) -> Result<Snapshot, SnapshotError> {
        // A sandboxed process cannot write the repository's Git directory:
        // no attempt, no failure, and the work waits for another context.
        if crate::sandbox_context::current_process_sandboxed() {
            let error = SnapshotError::Sandboxed;
            crate::phase_telemetry::add(error.counter(), Duration::ZERO);
            return Err(error);
        }
        let registered = matches!(crate::git::checked_worktree_git_dir(worktree), Ok(Some(_)));
        let orphan = if registered {
            None
        } else {
            self.orphan_snapshot_target(session)
        };
        if !registered && orphan.is_none() {
            return Err(SnapshotError::Io(
                "the checkout has no Git registration and no recorded head".into(),
            ));
        }
        let request = SnapshotRequest {
            session_id: session.id,
            close_reason: format!("{:?}", session.status).to_lowercase(),
            orphan,
        };
        let result = snapshot_checkout_at(worktree, &request, deadline);
        if let Err(error) = &result {
            crate::phase_telemetry::add(error.counter(), Duration::ZERO);
            error.record_sample();
        }
        result
    }

    /// The recorded head of a checkout whose registration is gone: the
    /// session branch's tip, else the last accepted or adopted head.
    fn orphan_snapshot_target(&self, session: &crate::Session) -> Option<Orphan> {
        let common_dir = self.repo_handle().git_common_dir().ok()?;
        let tip = crate::git::run_snapshot_git(
            &SnapshotGitCall {
                cwd: self.main_root(),
                env: &[],
                index: None,
                stdin: None,
                owned_group: false,
            },
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{}^{{commit}}", session.branch),
            ],
        )
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string());
        let head = tip
            .or_else(|| session.accepted_session_head.clone())
            .or_else(|| session.adopted_head.clone())
            .filter(|head| is_object_id(head))?;
        Some(Orphan { common_dir, head })
    }

    /// Snapshot before a removal path acts. A failure is recorded and
    /// otherwise ignored: the paths that call this keep their own proofs.
    /// The retirement decision uses [`Self::snapshot_for_retirement_within`],
    /// where a failure is a hard stop.
    pub(crate) fn snapshot_before_removal_within(
        &self,
        session: &crate::Session,
        worktree: &Path,
        budget: Duration,
    ) {
        if let Err(error) = self.snapshot_for_retirement_within(session, worktree, budget) {
            // Skipped, not failed: counted by `snapshot_checkout`.
            if matches!(error, SnapshotError::Sandboxed) {
                return;
            }
            crate::phase_telemetry::attach(
                "checkout_snapshot_last_failure",
                serde_json::json!(error.cause()),
            );
        }
    }

    /// [`Self::snapshot_checkout`] under its own budget, apart from the
    /// caller's Git deadline: the removal that follows keeps all of the time
    /// it was granted. The failure is returned.
    pub(crate) fn snapshot_for_retirement_within(
        &self,
        session: &crate::Session,
        worktree: &Path,
        budget: Duration,
    ) -> Result<Snapshot, SnapshotError> {
        crate::git::without_git_deadline(|| {
            self.snapshot_checkout(session, worktree, Instant::now() + budget)
        })
    }
}

/// The budget of a snapshot taken inside a lap that ends at `lap_end`:
/// half of what is left, at most [`SNAPSHOT_BUDGET`].
pub(crate) fn lap_budget(lap_end: Instant) -> Duration {
    (lap_end.saturating_duration_since(Instant::now()) / 2).min(SNAPSHOT_BUDGET)
}

/// Closed sessions examined by one backfill pass, at most.
const BACKFILL_PAGE: usize = 64;
/// Snapshots one backfill pass takes, at most.
const BACKFILL_SNAPSHOTS_PER_PASS: usize = 3;
/// Wall-clock budget of one backfill pass.
const BACKFILL_BUDGET: Duration = Duration::from_secs(90);
const BACKFILL_CURSOR_KEY: &str = "checkout_snapshot.backfill.cursor";
const BACKFILL_DUE_KEY: &str = "checkout_snapshot.backfill.next_due_ms";
/// Gap after a pass that took snapshots (more may remain).
const BACKFILL_BUSY_GAP_MS: i64 = 60_000;
/// Gap after a pass that found nothing to take.
const BACKFILL_IDLE_GAP_MS: i64 = 3_600_000;

impl super::Broker {
    /// Paced backfill: snapshot closed sessions whose checkout still exists
    /// and has no snapshot ref, a few per pass. Yields to memory pressure
    /// like the other unattended lanes.
    pub(crate) fn run_snapshot_backfill_lane(&self) {
        // A sandboxed worker cannot write snapshots: leave the pass due for
        // a context that can.
        if crate::sandbox_context::current_process_sandboxed() {
            crate::phase_telemetry::add("checkout_snapshot_skipped_sandboxed", Duration::ZERO);
            return;
        }
        let now = crate::clock::epoch_ms();
        let due = self
            .store_ref()
            .meta_get(BACKFILL_DUE_KEY)
            .ok()
            .flatten()
            .and_then(|text| text.parse::<i64>().ok())
            .is_none_or(|next| next <= now);
        if !due {
            return;
        }
        let _span = crate::phase_telemetry::span("checkout_snapshot_backfill");
        let deadline = Instant::now() + BACKFILL_BUDGET;
        let mut taken = 0_usize;
        let gap = (|| {
            if matches!(
                crate::gc::unattended_pacing::unattended_pressure_check(Some(deadline)),
                crate::gc::unattended_pacing::PressureVerdict::MemoryBackoff
            ) {
                crate::phase_telemetry::add(
                    "checkout_snapshot_backfill_pressure_yield",
                    Duration::ZERO,
                );
                return BACKFILL_BUSY_GAP_MS * 10;
            }
            let existing = self.existing_snapshot_sessions();
            let cursor = self
                .store_ref()
                .meta_get(BACKFILL_CURSOR_KEY)
                .ok()
                .flatten()
                .and_then(|text| text.parse::<i64>().ok())
                .unwrap_or(0);
            let Ok(page) = self
                .store_ref()
                .closed_spawned_sessions_after(cursor, BACKFILL_PAGE)
            else {
                return BACKFILL_BUSY_GAP_MS * 10;
            };
            let mut next_cursor = cursor;
            let wrapped = page.is_empty();
            for session in page {
                if Instant::now() >= deadline || taken >= BACKFILL_SNAPSHOTS_PER_PASS {
                    break;
                }
                next_cursor = session.id;
                crate::phase_telemetry::add("checkout_snapshot_backfill_examined", Duration::ZERO);
                if existing.contains(&session.id) {
                    continue;
                }
                let worktree = PathBuf::from(&session.worktree_path);
                if !matches!(std::fs::symlink_metadata(&worktree), Ok(m) if m.is_dir() && !m.file_type().is_symlink())
                {
                    continue;
                }
                // A later session owns the path: the folder is not this one's.
                if self
                    .store_ref()
                    .sessions_at_worktree_path(&session.worktree_path)
                    .map(|rows| rows.iter().any(|row| row.id > session.id))
                    .unwrap_or(true)
                {
                    crate::phase_telemetry::add(
                        "checkout_snapshot_backfill_superseded",
                        Duration::ZERO,
                    );
                    continue;
                }
                if !matches!(
                    self.is_broker_owned_worktree_checked(&session, &worktree),
                    Ok(true)
                ) {
                    crate::phase_telemetry::add(
                        "checkout_snapshot_backfill_not_owned",
                        Duration::ZERO,
                    );
                    continue;
                }
                match self.snapshot_checkout(
                    &session,
                    &worktree,
                    deadline.min(Instant::now() + SNAPSHOT_BUDGET),
                ) {
                    Ok(_) => {
                        taken += 1;
                        crate::phase_telemetry::add(
                            "checkout_snapshot_backfill_taken",
                            Duration::ZERO,
                        );
                    }
                    Err(error) => {
                        crate::phase_telemetry::add(
                            "checkout_snapshot_backfill_failed",
                            Duration::ZERO,
                        );
                        crate::phase_telemetry::attach(
                            "checkout_snapshot_backfill_last_failure",
                            serde_json::json!(error.cause()),
                        );
                    }
                }
            }
            crate::warn_unrecorded(
                "record the snapshot backfill cursor",
                self.store_ref().meta_set(
                    BACKFILL_CURSOR_KEY,
                    &if wrapped { 0 } else { next_cursor }.to_string(),
                ),
            );
            if taken > 0 || !wrapped {
                BACKFILL_BUSY_GAP_MS
            } else {
                BACKFILL_IDLE_GAP_MS
            }
        })();
        crate::warn_unrecorded(
            "schedule the snapshot backfill",
            self.store_ref()
                .meta_set(BACKFILL_DUE_KEY, &now.saturating_add(gap).to_string()),
        );
    }

    /// Session ids that already have a snapshot ref, from one listing.
    fn existing_snapshot_sessions(&self) -> std::collections::BTreeSet<i64> {
        crate::git::run_snapshot_git(
            &SnapshotGitCall {
                cwd: self.main_root(),
                env: &[],
                index: None,
                stdin: None,
                owned_group: false,
            },
            &["for-each-ref", "--format=%(refname)", SNAPSHOT_REF_PREFIX],
        )
        .ok()
        .filter(|output| output.status.success())
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter_map(|line| line.strip_prefix(SNAPSHOT_REF_PREFIX))
                .filter_map(|id| id.parse::<i64>().ok())
                .collect()
        })
        .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests;
