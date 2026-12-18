//! What the janitor may remove, and the removal itself.
//!
//! Every rule names an exact root and an exact shape below it; nothing is
//! chosen by a name pattern outside those roots. Walks never follow a
//! symbolic link, never cross onto another device and stop at the pass
//! deadline (an unfinished walk proposes nothing for that entry). A removal
//! re-reads the entry's recency just before it, refuses a path with a link
//! anywhere between its root and itself, renames a whole entry aside first
//! (the [`crate::storage_ledger::evict`] pattern) and deletes it without
//! following links; single files are unlinked in place, which is atomic.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};

/// Prefix of an entry renamed aside for removal (swept on the next pass
/// when a deadline interrupted its deletion).
pub const ASIDE_PREFIX: &str = ".aethyme-janitor-evicting-";
/// Directory entries one rule's walk may visit, at most.
pub const WALK_ENTRY_LIMIT: u64 = 2_000_000;
const DAY_MS: u64 = 24 * 60 * 60 * 1000;
const HOUR_MS: u64 = 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleId {
    AgentScratch,
    DerivedData,
    UserCaches,
    CargoRegistryCache,
    CargoRegistrySrc,
    CargoGitCheckouts,
    TaskOutput,
    RustToolchain,
    NodeImage,
}

impl RuleId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AgentScratch => "agent_scratch",
            Self::DerivedData => "derived_data",
            Self::UserCaches => "user_caches",
            Self::CargoRegistryCache => "cargo_registry_cache",
            Self::CargoRegistrySrc => "cargo_registry_src",
            Self::CargoGitCheckouts => "cargo_git_checkouts",
            Self::TaskOutput => "task_output",
            Self::RustToolchain => "rust_toolchain",
            Self::NodeImage => "node_image",
        }
    }
}

/// How a candidate goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removal {
    /// The whole directory (or file), renamed aside first.
    Entry,
    /// These old regular files inside the candidate directory, each one
    /// unlinked; directories they leave empty go after them.
    Files(Vec<PathBuf>),
}

/// One proposed removal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub rule: RuleId,
    /// The exact configured root the candidate was found under (trusted).
    pub root: PathBuf,
    pub path: PathBuf,
    pub bytes: u64,
    pub files: u64,
    /// Nothing at or below the path changed after this (epoch ms).
    pub cutoff_ms: u64,
    pub removal: Removal,
}

/// What reports show of a candidate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateView {
    pub rule: RuleId,
    pub path: PathBuf,
    pub bytes: u64,
    pub files: u64,
}

impl Candidate {
    pub fn view(&self) -> CandidateView {
        CandidateView {
            rule: self.rule,
            path: self.path.clone(),
            bytes: self.bytes,
            files: self.files,
        }
    }
}

/// Something a rule looked at and kept, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skip {
    pub rule: RuleId,
    pub path: PathBuf,
    pub reason: String,
}

/// Candidates and skips of one or more rules.
#[derive(Debug, Default)]
pub struct Discovery {
    pub candidates: Vec<Candidate>,
    pub skipped: Vec<Skip>,
    /// The pass deadline stopped a walk.
    pub deadline_hit: bool,
}

impl Discovery {
    pub fn skip(&mut self, rule: RuleId, path: &Path, reason: impl Into<String>) {
        self.skipped.push(Skip {
            rule,
            path: path.to_path_buf(),
            reason: reason.into(),
        });
    }
}

pub fn days_ago(now_ms: u64, days: u64) -> u64 {
    now_ms.saturating_sub(days.saturating_mul(DAY_MS))
}

pub fn hours_ago(now_ms: u64, hours: u64) -> u64 {
    now_ms.saturating_sub(hours.saturating_mul(HOUR_MS))
}

fn mtime_ms(metadata: &fs::Metadata) -> u64 {
    crate::storage_ledger::mtime_ms(metadata)
}

/// Names under `~/Library/Caches` the janitor never touches: Apple's own
/// caches (left to macOS) and Aethyme's host cache (owned by the storage
/// ledger, which budgets it).
pub fn cache_excluded(name: &str) -> bool {
    name.starts_with("com.apple.")
        || matches!(name, "CloudKit" | "FamilyCircle")
        || name.eq_ignore_ascii_case("aethyme")
}

/// Why a walk stopped without an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkStop {
    Deadline,
    EntryLimit,
}

impl WalkStop {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Deadline => "pass_budget_exhausted",
            Self::EntryLimit => "walk_entry_limit",
        }
    }
}

/// What a walk of one tree found.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Walked {
    /// Regular files unchanged since before the cutoff.
    pub old_files: Vec<PathBuf>,
    pub old_bytes: u64,
    pub total_bytes: u64,
    pub total_files: u64,
    /// The newest modification seen at or below the root (epoch ms).
    pub newest_ms: u64,
    /// A name `protect` flagged was found (the walk stops descending there).
    pub protected: Option<String>,
}

/// Walk `root` without following links or crossing devices, until
/// `deadline` or `limit` entries. `protect(name)` names an entry that marks
/// the whole tree as someone else's: the walk records it and stops.
pub fn walk(
    root: &Path,
    cutoff_ms: u64,
    deadline: Instant,
    limit: u64,
    protect: &dyn Fn(&str) -> Option<String>,
) -> Result<Walked, WalkStop> {
    let mut walked = Walked::default();
    let Ok(top) = fs::symlink_metadata(root) else {
        return Ok(walked);
    };
    let device = top.dev();
    walked.newest_ms = mtime_ms(&top);
    if !top.is_dir() {
        if top.is_file() {
            walked.total_files = 1;
            walked.total_bytes = top.len();
            if walked.newest_ms < cutoff_ms {
                walked.old_files.push(root.to_path_buf());
                walked.old_bytes = top.len();
            }
        }
        return Ok(walked);
    }
    let mut stack = vec![root.to_path_buf()];
    let mut visited = 0_u64;
    while let Some(directory) = stack.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > limit {
                return Err(WalkStop::EntryLimit);
            }
            if visited.is_multiple_of(256) && Instant::now() >= deadline {
                return Err(WalkStop::Deadline);
            }
            let name = entry.file_name();
            if let Some(reason) = name.to_str().and_then(protect) {
                walked.protected = Some(reason);
                return Ok(walked);
            }
            let path = entry.path();
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                continue;
            };
            let modified = mtime_ms(&metadata);
            walked.newest_ms = walked.newest_ms.max(modified);
            if metadata.dev() != device {
                continue;
            }
            if metadata.is_dir() {
                stack.push(path);
            } else if metadata.is_file() {
                walked.total_files += 1;
                walked.total_bytes = walked.total_bytes.saturating_add(metadata.len());
                if modified < cutoff_ms {
                    walked.old_bytes = walked.old_bytes.saturating_add(metadata.len());
                    walked.old_files.push(path);
                }
            }
            // A symbolic link (or socket, FIFO) is neither followed nor
            // proposed: only regular files go one by one.
        }
    }
    if Instant::now() >= deadline {
        return Err(WalkStop::Deadline);
    }
    Ok(walked)
}

fn no_protection(_: &str) -> Option<String> {
    None
}

/// The real directories directly inside `root`, sorted, skipping links and
/// the janitor's own aside entries.
pub fn child_directories(root: &Path) -> Vec<(String, PathBuf)> {
    let mut children: Vec<(String, PathBuf)> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).ok()?;
            (metadata.is_dir() && !name.starts_with(ASIDE_PREFIX)).then_some((name, path))
        })
        .collect();
    children.sort();
    children
}

/// Old files under each child of `root` (one candidate per child holding
/// any): `~/Library/Caches/*` and `~/.cargo/registry/cache/*`.
pub fn old_files_per_child(
    rule: RuleId,
    root: &Path,
    cutoff_ms: u64,
    deadline: Instant,
    excluded: &dyn Fn(&str, &Path) -> Option<&'static str>,
    out: &mut Discovery,
) {
    for (name, path) in child_directories(root) {
        if let Some(reason) = excluded(&name, &path) {
            out.skip(rule, &path, reason);
            continue;
        }
        match walk(&path, cutoff_ms, deadline, WALK_ENTRY_LIMIT, &no_protection) {
            Ok(walked) if !walked.old_files.is_empty() => out.candidates.push(Candidate {
                rule,
                root: root.to_path_buf(),
                path,
                bytes: walked.old_bytes,
                files: walked.old_files.len() as u64,
                cutoff_ms,
                removal: Removal::Files(walked.old_files),
            }),
            Ok(_) => {}
            Err(stop) => {
                out.deadline_hit |= stop == WalkStop::Deadline;
                out.skip(rule, &path, stop.reason());
                if stop == WalkStop::Deadline {
                    return;
                }
            }
        }
    }
}

/// The newest change among an entry and its direct children (bounded): the
/// recency of a directory whose contents are rewritten as a unit (an Xcode
/// project's DerivedData, an extracted crate, a git checkout revision).
pub fn shallow_recency(path: &Path) -> Option<u64> {
    let mut newest = mtime_ms(&fs::symlink_metadata(path).ok()?);
    for entry in fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .take(1000)
    {
        if let Ok(metadata) = fs::symlink_metadata(entry.path()) {
            newest = newest.max(mtime_ms(&metadata));
        }
    }
    Some(newest)
}

/// Whole directories directly inside each of `parents` whose shallow
/// recency is before the cutoff, sized with a bounded walk.
pub fn whole_entries(
    rule: RuleId,
    root: &Path,
    parents: &[PathBuf],
    cutoff_ms: u64,
    deadline: Instant,
    out: &mut Discovery,
) {
    for parent in parents {
        for (_, path) in child_directories(parent) {
            if Instant::now() >= deadline {
                out.deadline_hit = true;
                out.skip(rule, &path, WalkStop::Deadline.reason());
                return;
            }
            let Some(recency) = shallow_recency(&path) else {
                continue;
            };
            if recency >= cutoff_ms {
                continue;
            }
            match walk(&path, u64::MAX, deadline, WALK_ENTRY_LIMIT, &no_protection) {
                Ok(walked) => out.candidates.push(Candidate {
                    rule,
                    root: root.to_path_buf(),
                    path,
                    bytes: walked.total_bytes,
                    files: walked.total_files,
                    cutoff_ms,
                    removal: Removal::Entry,
                }),
                Err(stop) => {
                    out.deadline_hit |= stop == WalkStop::Deadline;
                    out.skip(rule, &path, stop.reason());
                }
            }
        }
    }
}

/// Registries under a cargo directory (`registry/src/<index>`,
/// `git/checkouts/<repository>`).
pub fn second_level(root: &Path) -> Vec<PathBuf> {
    child_directories(root)
        .into_iter()
        .map(|(_, path)| path)
        .collect()
}

/// Claude Code background-task output files: exactly
/// `<agent temp>/<project>/<session>/tasks/<file>`, never inside the
/// scratchpads (`s/`), never inside an Aethyme-owned directory. The agent
/// temp root and every project, session and `tasks` directory on the way
/// must be trusted (`distrust` names why one is not, `missing` included).
pub fn task_outputs(
    agent_temp: &Path,
    cutoff_ms: u64,
    deadline: Instant,
    aethyme_owned: &dyn Fn(&str) -> bool,
    distrust: &dyn Fn(&Path) -> Option<&'static str>,
    out: &mut Discovery,
) {
    let rule = RuleId::TaskOutput;
    match distrust(agent_temp) {
        None => {}
        Some("missing") => return,
        Some(reason) => {
            out.skip(rule, agent_temp, format!("untrusted_directory ({reason})"));
            return;
        }
    }
    let mut files = Vec::new();
    let mut bytes = 0_u64;
    let trusted = |path: &Path, out: &mut Discovery| match distrust(path) {
        None => true,
        Some("missing") => false,
        Some(reason) => {
            out.skip(rule, path, format!("untrusted_directory ({reason})"));
            false
        }
    };
    for (project_name, project) in child_directories(agent_temp) {
        if project_name == "s" || aethyme_owned(&project_name) || !trusted(&project, out) {
            continue;
        }
        for (session_name, session) in child_directories(&project) {
            if aethyme_owned(&session_name) || !trusted(&session, out) {
                continue;
            }
            let tasks = session.join("tasks");
            if !trusted(&tasks, out) {
                continue;
            }
            if Instant::now() >= deadline {
                out.deadline_hit = true;
                out.skip(rule, &tasks, WalkStop::Deadline.reason());
                break;
            }
            for entry in fs::read_dir(&tasks).into_iter().flatten().flatten() {
                let path = entry.path();
                let Ok(metadata) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if metadata.is_file() && mtime_ms(&metadata) < cutoff_ms {
                    bytes = bytes.saturating_add(metadata.len());
                    files.push(path);
                }
            }
        }
    }
    if !files.is_empty() {
        out.candidates.push(Candidate {
            rule,
            root: agent_temp.to_path_buf(),
            path: agent_temp.to_path_buf(),
            bytes,
            files: files.len() as u64,
            cutoff_ms,
            removal: Removal::Files(files),
        });
    }
}

/// Whether `path` lies under `root` through plain directories only (the
/// root itself is trusted: it is an exact configured path).
pub fn link_free_below(root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    let Some(relative) = relative.to_str() else {
        return false;
    };
    crate::storage_ledger::evict::link_free(root, relative)
}

/// What removing one candidate did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Removed {
    pub files: u64,
    pub bytes: u64,
    /// Files or entries kept at removal because they changed, moved or
    /// turned into something else after discovery.
    pub refused: u64,
    /// The deadline stopped the removal (an aside remainder is swept later).
    pub interrupted: bool,
}

/// Remove `candidate`. `recheck` re-judges a whole entry just before it is
/// renamed aside (`Some(reason)` keeps it).
pub fn remove(
    candidate: &Candidate,
    recheck: &dyn Fn(&Candidate) -> Option<String>,
    beat: &mut dyn FnMut(),
    deadline: Instant,
) -> Result<Removed, String> {
    let _span = crate::phase_telemetry::span("host_janitor_remove");
    let mut removed = Removed::default();
    match &candidate.removal {
        Removal::Files(files) => {
            let mut parents = BTreeSet::new();
            for (index, file) in files.iter().enumerate() {
                if index % 256 == 0 {
                    beat();
                    if Instant::now() >= deadline {
                        removed.interrupted = true;
                        break;
                    }
                }
                // Re-read just before unlinking: still a plain, old, regular
                // file reached through plain directories.
                let current = match fs::symlink_metadata(file) {
                    Ok(metadata) => metadata,
                    Err(_) => continue,
                };
                if !current.is_file()
                    || mtime_ms(&current) >= candidate.cutoff_ms
                    || !link_free_below(&candidate.root, file)
                {
                    removed.refused += 1;
                    continue;
                }
                match fs::remove_file(file) {
                    Ok(()) => {
                        removed.files += 1;
                        removed.bytes = removed
                            .bytes
                            .saturating_add(crate::storage_ledger::allocated(&current));
                        if let Some(parent) = file.parent() {
                            parents.insert(parent.to_path_buf());
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => removed.refused += 1,
                }
            }
            // Directories the deletions emptied, deepest first, never the
            // candidate itself or anything above it.
            let mut parents: Vec<PathBuf> = parents.into_iter().collect();
            parents.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
            for parent in parents {
                let mut current = parent;
                while current.starts_with(&candidate.path) && current != candidate.path {
                    if fs::remove_dir(&current).is_err() {
                        break;
                    }
                    match current.parent() {
                        Some(parent) => current = parent.to_path_buf(),
                        None => break,
                    }
                }
            }
        }
        Removal::Entry => {
            if !link_free_below(&candidate.root, &candidate.path) {
                removed.refused += 1;
                crate::phase_telemetry::add("host_janitor_refused_at_removal", Default::default());
                return Ok(removed);
            }
            if let Some(_reason) = recheck(candidate) {
                removed.refused += 1;
                crate::phase_telemetry::add("host_janitor_refused_at_removal", Default::default());
                return Ok(removed);
            }
            let parent = candidate
                .path
                .parent()
                .ok_or_else(|| "a candidate has no parent".to_string())?;
            let aside = parent.join(format!(
                "{ASIDE_PREFIX}{}-{}",
                std::process::id(),
                crate::storage_ledger::now_ms()
            ));
            fs::rename(&candidate.path, &aside)
                .map_err(|error| format!("rename aside {}: {error}", candidate.path.display()))?;
            let (done, bytes) =
                crate::storage_ledger::evict::delete_tree_measured(&aside, beat, Some(deadline))
                    .map_err(|error| format!("delete {}: {error}", aside.display()))?;
            removed.files = candidate.files;
            removed.bytes = bytes;
            removed.interrupted = !done;
        }
    }
    Ok(removed)
}

/// Delete what an interrupted pass left renamed aside in `parent`.
pub fn sweep_aside(parent: &Path, beat: &mut dyn FnMut(), deadline: Instant) {
    for (name, path) in fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.path())))
    {
        if name.starts_with(ASIDE_PREFIX) {
            crate::warn_unrecorded(
                "remove an interrupted host janitor eviction",
                crate::storage_ledger::evict::delete_tree(&path, beat, Some(deadline)),
            );
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    pub(crate) fn age(path: &Path, days: u64) {
        let when = SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60 + 60);
        let file = fs::File::options()
            .write(path.is_file())
            .read(true)
            .open(path)
            .unwrap();
        file.set_modified(when).unwrap();
    }

    pub(crate) fn age_hours(path: &Path, hours: u64) {
        let when = SystemTime::now() - Duration::from_secs(hours * 60 * 60 + 60);
        let file = fs::File::options()
            .write(path.is_file())
            .read(true)
            .open(path)
            .unwrap();
        file.set_modified(when).unwrap();
    }

    fn later() -> Instant {
        Instant::now() + Duration::from_secs(60)
    }

    fn write(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn cache_exclusions_keep_apple_and_aethyme() {
        for name in [
            "com.apple.Safari",
            "CloudKit",
            "FamilyCircle",
            "Aethyme",
            "aethyme",
        ] {
            assert!(cache_excluded(name), "{name}");
        }
        for name in ["Homebrew", "pip", "com.google.Chrome", "AethymeX"] {
            assert!(!cache_excluded(name), "{name}");
        }
    }

    #[test]
    fn old_files_rule_proposes_only_old_regular_files_and_never_follows_links() {
        let tmp = tempfile::tempdir().unwrap();
        let caches = tmp.path().join("Caches");
        let outside = tmp.path().join("outside");
        write(&caches.join("Tool/old.bin"), b"old-bytes");
        write(&caches.join("Tool/deep/older.bin"), b"older");
        write(&caches.join("Tool/fresh.bin"), b"fresh");
        write(&outside.join("victim.bin"), b"must survive");
        age(&caches.join("Tool/old.bin"), 40);
        age(&caches.join("Tool/deep/older.bin"), 40);
        age(&outside.join("victim.bin"), 400);
        std::os::unix::fs::symlink(&outside, caches.join("Tool/link")).unwrap();
        std::os::unix::fs::symlink(&outside, caches.join("Linked")).unwrap();
        write(&caches.join("com.apple.thing/x"), b"apple");
        age(&caches.join("com.apple.thing/x"), 400);
        let mut out = Discovery::default();
        let cutoff = days_ago(crate::storage_ledger::now_ms(), 30);
        old_files_per_child(
            RuleId::UserCaches,
            &caches,
            cutoff,
            later(),
            &|name, _| cache_excluded(name).then_some("excluded"),
            &mut out,
        );
        assert_eq!(out.candidates.len(), 1, "{:?}", out.candidates);
        let candidate = &out.candidates[0];
        assert_eq!(candidate.path, caches.join("Tool"));
        assert_eq!(candidate.files, 2);
        assert_eq!(out.skipped.len(), 1, "{:?}", out.skipped);
        let removed = remove(candidate, &|_| None, &mut || {}, later()).unwrap();
        assert_eq!(removed.files, 2);
        assert!(!caches.join("Tool/old.bin").exists());
        assert!(!caches.join("Tool/deep").exists(), "emptied directories go");
        assert!(caches.join("Tool/fresh.bin").exists());
        assert!(outside.join("victim.bin").exists(), "link targets survive");
        assert!(fs::symlink_metadata(caches.join("Tool/link")).is_ok());
    }

    #[test]
    fn a_file_touched_after_discovery_is_refused_at_removal() {
        let tmp = tempfile::tempdir().unwrap();
        let caches = tmp.path().join("Caches");
        write(&caches.join("Tool/old.bin"), b"old");
        age(&caches.join("Tool/old.bin"), 40);
        let mut out = Discovery::default();
        let cutoff = days_ago(crate::storage_ledger::now_ms(), 30);
        old_files_per_child(
            RuleId::UserCaches,
            &caches,
            cutoff,
            later(),
            &|_, _| None,
            &mut out,
        );
        fs::write(caches.join("Tool/old.bin"), b"rewritten now").unwrap();
        let removed = remove(&out.candidates[0], &|_| None, &mut || {}, later()).unwrap();
        assert_eq!((removed.files, removed.refused), (0, 1));
        assert!(caches.join("Tool/old.bin").exists());
    }

    #[test]
    fn a_path_through_a_symlink_below_the_root_is_never_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let real = tmp.path().join("real");
        write(&real.join("entry/file"), b"keep");
        fs::create_dir_all(&root).unwrap();
        std::os::unix::fs::symlink(&real, root.join("via")).unwrap();
        let candidate = Candidate {
            rule: RuleId::DerivedData,
            root: root.clone(),
            path: root.join("via/entry"),
            bytes: 4,
            files: 1,
            cutoff_ms: u64::MAX,
            removal: Removal::Entry,
        };
        let removed = remove(&candidate, &|_| None, &mut || {}, later()).unwrap();
        assert_eq!(removed.refused, 1);
        assert!(real.join("entry/file").exists());
        let files = Candidate {
            removal: Removal::Files(vec![root.join("via/entry/file")]),
            path: root.join("via"),
            ..candidate
        };
        let removed = remove(&files, &|_| None, &mut || {}, later()).unwrap();
        assert_eq!(removed.refused, 1);
        assert!(real.join("entry/file").exists());
    }

    #[test]
    fn whole_entries_go_by_shallow_recency_renamed_aside_first() {
        let tmp = tempfile::tempdir().unwrap();
        let derived = tmp.path().join("DerivedData");
        write(&derived.join("Old-abc/Build/x.o"), b"object");
        write(&derived.join("New-def/Build/y.o"), b"object");
        age(&derived.join("Old-abc/Build/x.o"), 20);
        age(&derived.join("Old-abc/Build"), 20);
        age(&derived.join("Old-abc"), 20);
        let mut out = Discovery::default();
        let cutoff = days_ago(crate::storage_ledger::now_ms(), 14);
        whole_entries(
            RuleId::DerivedData,
            &derived,
            std::slice::from_ref(&derived),
            cutoff,
            later(),
            &mut out,
        );
        assert_eq!(out.candidates.len(), 1);
        assert_eq!(out.candidates[0].path, derived.join("Old-abc"));
        let kept = remove(
            &out.candidates[0],
            &|_| Some("changed".into()),
            &mut || {},
            later(),
        )
        .unwrap();
        assert_eq!(kept.refused, 1);
        assert!(derived.join("Old-abc").exists());
        let removed = remove(&out.candidates[0], &|_| None, &mut || {}, later()).unwrap();
        assert!(!removed.interrupted);
        assert!(!derived.join("Old-abc").exists());
        assert!(derived.join("New-def/Build/y.o").exists());
        assert!(
            child_directories(&derived)
                .iter()
                .all(|(name, _)| !name.starts_with(ASIDE_PREFIX))
        );
    }

    #[test]
    fn task_outputs_match_only_the_exact_claude_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let agent = tmp.path().join("claude-501");
        let old = agent.join("-Users-me-repo/0b1c/tasks/abc.output");
        let fresh = agent.join("-Users-me-repo/0b1c/tasks/new.output");
        let in_scratch = agent.join("s/123/scratchpad/proj/tasks/notes.txt");
        let in_aethyme = agent.join("ae501/0b1c/tasks/x.output");
        for path in [&old, &fresh, &in_scratch, &in_aethyme] {
            write(path, b"output");
        }
        for path in [&old, &in_scratch, &in_aethyme] {
            age(path, 10);
        }
        let mut out = Discovery::default();
        let cutoff = days_ago(crate::storage_ledger::now_ms(), 7);
        task_outputs(
            &agent,
            cutoff,
            later(),
            &|name| name == "ae501",
            &|_| None,
            &mut out,
        );
        assert_eq!(out.candidates.len(), 1);
        assert_eq!(out.candidates[0].removal, Removal::Files(vec![old.clone()]));
        remove(&out.candidates[0], &|_| None, &mut || {}, later()).unwrap();
        assert!(!old.exists() && fresh.exists() && in_scratch.exists() && in_aethyme.exists());
        assert!(old.parent().unwrap().exists(), "the tasks directory stays");
    }

    #[test]
    fn walks_stop_at_the_deadline_without_proposing() {
        let tmp = tempfile::tempdir().unwrap();
        let caches = tmp.path().join("Caches");
        write(&caches.join("Tool/old.bin"), b"old");
        age(&caches.join("Tool/old.bin"), 40);
        let mut out = Discovery::default();
        old_files_per_child(
            RuleId::UserCaches,
            &caches,
            u64::MAX,
            Instant::now(),
            &|_, _| None,
            &mut out,
        );
        assert!(out.candidates.is_empty());
        assert!(out.deadline_hit);
        assert_eq!(out.skipped[0].reason, "pass_budget_exhausted");
    }

    #[test]
    fn task_outputs_skip_untrusted_roots_projects_and_sessions() {
        use crate::host_janitor::scratch::untrusted_directory;
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        let tmp = tempfile::tempdir().unwrap();
        let agent = tmp.path().join("claude-501");
        let good = agent.join("-Users-me-good/0b1c/tasks/a.output");
        let shared = agent.join("-Users-me-shared/0b1c/tasks/b.output");
        let victim = tmp.path().join("victim/tasks/c.output");
        for path in [&good, &shared, &victim] {
            write(path, b"output");
            age(path, 10);
        }
        fs::set_permissions(
            agent.join("-Users-me-shared"),
            fs::Permissions::from_mode(0o777),
        )
        .unwrap();
        let linked_session = agent.join("-Users-me-good/linked");
        std::os::unix::fs::symlink(tmp.path().join("victim"), &linked_session).unwrap();
        let cutoff = days_ago(crate::storage_ledger::now_ms(), 7);
        let run = |owner: u32| {
            let mut out = Discovery::default();
            task_outputs(
                &agent,
                cutoff,
                later(),
                &|_| false,
                &|path| untrusted_directory(path, owner),
                &mut out,
            );
            out
        };
        let out = run(me);
        assert_eq!(out.candidates.len(), 1);
        assert_eq!(
            out.candidates[0].removal,
            Removal::Files(vec![good.clone()])
        );
        assert_eq!(out.skipped.len(), 1, "{:?}", out.skipped);
        assert_eq!(out.skipped[0].path, agent.join("-Users-me-shared"));
        assert_eq!(
            out.skipped[0].reason,
            "untrusted_directory (group_or_world_writable)"
        );
        // Another user's root (owner injected): the whole rule is skipped.
        let out = run(me.wrapping_add(1));
        assert!(out.candidates.is_empty());
        assert_eq!(out.skipped.len(), 1);
        assert_eq!(out.skipped[0].reason, "untrusted_directory (foreign_owner)");
        // A linked root: skipped, never followed.
        let linked_root = tmp.path().join("claude-linked");
        std::os::unix::fs::symlink(&agent, &linked_root).unwrap();
        let mut out = Discovery::default();
        task_outputs(
            &linked_root,
            cutoff,
            later(),
            &|_| false,
            &|path| untrusted_directory(path, me),
            &mut out,
        );
        assert!(out.candidates.is_empty());
        assert_eq!(out.skipped[0].reason, "untrusted_directory (symlink)");
        assert!(victim.is_file());
    }

    #[test]
    fn sweep_aside_removes_interrupted_evictions_only() {
        let tmp = tempfile::tempdir().unwrap();
        write(&tmp.path().join(format!("{ASIDE_PREFIX}1-2/x")), b"x");
        write(&tmp.path().join("keep/x"), b"x");
        sweep_aside(tmp.path(), &mut || {}, later());
        assert!(!tmp.path().join(format!("{ASIDE_PREFIX}1-2")).exists());
        assert!(tmp.path().join("keep/x").exists());
    }
}
