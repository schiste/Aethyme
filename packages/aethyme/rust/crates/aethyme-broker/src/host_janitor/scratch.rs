//! Idle Claude Code scratchpads (`<agent temp>/s/<id>`), and what keeps one.
//!
//! A scratchpad goes whole once nothing in it changed for the tier's idle
//! time and no process of this user has its working directory inside it.
//! It is kept, whatever its age, when it holds anything Aethyme owns: a
//! command-temp alias container (`ae<uid>`), a broker session scratch
//! container (`.aethyme-session-scratch`, marker `.aethyme-scratch-marker`)
//! or any other `.aethyme-*` entry, or when it contains or lies inside a
//! live Aethyme scratch directory this process knows of. When the process
//! working directories cannot be listed, every scratchpad is kept.
//!
//! The agent temp root lies in world-writable `/tmp`, so another local user
//! could pre-create it, `s/`, or a directory below them, as a link or as a
//! directory they own. Every directory the janitor descends into or renames
//! aside there must first pass [`untrusted_directory`]: a real directory, not
//! a link, owned by the janitor's user and writable by nobody else.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::rules::{self, Candidate, Discovery, Removal, RuleId, WALK_ENTRY_LIMIT};

/// The working directories of this user's processes, or why they are unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cwds {
    Known(Vec<PathBuf>),
    Unknown(String),
}

/// Whether a directory name inside the agent temp root is Aethyme's: the
/// command-temp alias container `ae<uid>`, the session scratch container and
/// its marker, or the janitor's own aside entries.
pub fn aethyme_owned_name(name: &str) -> bool {
    name.starts_with(".aethyme-")
        || name == crate::session_scratch::SCRATCH_CONTAINER
        || name == crate::session_scratch::SCRATCH_MARKER
        || name
            .strip_prefix("ae")
            .is_some_and(|uid| !uid.is_empty() && uid.bytes().all(|b| b.is_ascii_digit()))
}

/// Live Aethyme scratch directories this process can name: the session
/// scratch and command temp directories in its environment.
pub fn live_aethyme_scratch() -> Vec<PathBuf> {
    [
        crate::session_scratch::SESSION_SCRATCH_ENV,
        crate::command_temp::COMMAND_TEMP_ENV,
    ]
    .iter()
    .filter_map(std::env::var_os)
    .filter(|value| !value.is_empty())
    .map(PathBuf::from)
    .map(|path| std::fs::canonicalize(&path).unwrap_or(path))
    .collect()
}

/// Why the directory `metadata` describes (from `symlink_metadata`) may not
/// be trusted as one `owner_uid` alone controls, if it may not.
pub fn directory_distrust(metadata: &std::fs::Metadata, owner_uid: u32) -> Option<&'static str> {
    use std::os::unix::fs::MetadataExt;
    if metadata.file_type().is_symlink() {
        Some("symlink")
    } else if !metadata.is_dir() {
        Some("not_a_directory")
    } else if metadata.uid() != owner_uid {
        Some("foreign_owner")
    } else if metadata.mode() & 0o022 != 0 {
        Some("group_or_world_writable")
    } else {
        None
    }
}

/// Why `path` may not be trusted as a directory `owner_uid` alone controls,
/// if it may not; `missing` when it does not exist (or cannot be read).
pub fn untrusted_directory(path: &Path, owner_uid: u32) -> Option<&'static str> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => directory_distrust(&metadata, owner_uid),
        Err(_) => Some("missing"),
    }
}

/// The skip reason recorded for an untrusted directory.
pub fn untrusted_reason(reason: &str) -> String {
    format!("untrusted_directory ({reason})")
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Why `scratchpad` must be kept regardless of its age, if it must.
pub fn protected(scratchpad: &Path, cwds: &Cwds, live_scratch: &[PathBuf]) -> Option<&'static str> {
    let real = canonical(scratchpad);
    if live_scratch
        .iter()
        .any(|live| live.starts_with(&real) || real.starts_with(live))
    {
        return Some("aethyme_session_scratch");
    }
    match cwds {
        Cwds::Unknown(_) => Some("process_cwds_unknown"),
        Cwds::Known(cwds) if cwds.iter().any(|cwd| cwd.starts_with(&real)) => {
            Some("process_cwd_inside")
        }
        Cwds::Known(_) => None,
    }
}

fn aethyme_marker(name: &str) -> Option<String> {
    aethyme_owned_name(name).then(|| format!("aethyme_owned ({name})"))
}

/// Judge one scratchpad at `now_ms`: `Ok(candidate)` when it may go,
/// `Err(reason)` when it is kept. `root` is the agent temp root; it, `s/`
/// (where the scratchpad is renamed aside) and the scratchpad itself must
/// each be trusted directories of `owner_uid`.
#[allow(clippy::too_many_arguments)]
pub fn judge(
    root: &Path,
    scratchpad: &Path,
    owner_uid: u32,
    idle_hours: u64,
    now_ms: u64,
    deadline: Instant,
    cwds: &Cwds,
    live_scratch: &[PathBuf],
) -> Result<Candidate, String> {
    for directory in [root, &root.join("s"), scratchpad] {
        if let Some(reason) = untrusted_directory(directory, owner_uid) {
            return Err(untrusted_reason(reason));
        }
    }
    if let Some(reason) = protected(scratchpad, cwds, live_scratch) {
        return Err(reason.to_string());
    }
    let cutoff = rules::hours_ago(now_ms, idle_hours);
    let walked = rules::walk(
        scratchpad,
        cutoff,
        deadline,
        WALK_ENTRY_LIMIT,
        &aethyme_marker,
    )
    .map_err(|stop| stop.reason().to_string())?;
    if let Some(reason) = walked.protected {
        return Err(reason);
    }
    if walked.newest_ms >= cutoff {
        return Err(format!("changed within {idle_hours} h"));
    }
    Ok(Candidate {
        rule: RuleId::AgentScratch,
        root: root.to_path_buf(),
        path: scratchpad.to_path_buf(),
        bytes: walked.total_bytes,
        files: walked.total_files,
        cutoff_ms: cutoff,
        removal: Removal::Entry,
    })
}

/// Idle scratchpads under `<agent temp>/s`.
#[allow(clippy::too_many_arguments)]
pub fn discover(
    agent_temp: &Path,
    owner_uid: u32,
    idle_hours: u64,
    now_ms: u64,
    deadline: Instant,
    cwds: &Cwds,
    live_scratch: &[PathBuf],
    out: &mut Discovery,
) {
    let _span = crate::phase_telemetry::span("host_janitor_scratch_discover");
    let root = agent_temp.join("s");
    // The agent temp root and `s/` must be trusted: never a link, never
    // another user's, never writable by anyone else. Missing means nothing
    // to do; anything else is recorded and the rule skipped.
    for directory in [agent_temp, &root] {
        match untrusted_directory(directory, owner_uid) {
            None => {}
            Some("missing") => return,
            Some(reason) => {
                out.skip(RuleId::AgentScratch, directory, untrusted_reason(reason));
                return;
            }
        }
    }
    for (name, path) in rules::child_directories(&root) {
        if aethyme_owned_name(&name) {
            out.skip(
                RuleId::AgentScratch,
                &path,
                format!("aethyme_owned ({name})"),
            );
            continue;
        }
        match judge(
            agent_temp,
            &path,
            owner_uid,
            idle_hours,
            now_ms,
            deadline,
            cwds,
            live_scratch,
        ) {
            Ok(candidate) => out.candidates.push(candidate),
            Err(reason) => {
                if reason.starts_with("aethyme") {
                    crate::phase_telemetry::add("host_janitor_kept_aethyme_owned", Duration::ZERO);
                } else if reason == "process_cwd_inside" {
                    crate::phase_telemetry::add("host_janitor_kept_live_cwd", Duration::ZERO);
                } else if reason == rules::WalkStop::Deadline.reason() {
                    out.deadline_hit = true;
                }
                out.skip(RuleId::AgentScratch, &path, reason);
            }
        }
    }
}

/// The working directories of this user's processes, from one bounded
/// `lsof` run (`-a -d cwd -u <uid> -Fn`). Unknown when lsof is missing,
/// times out, overflows its output bound or lists nothing at all (it always
/// lists at least this process).
pub fn process_cwds(uid: u32, budget: Duration) -> Cwds {
    process_paths(uid, "cwd", budget)
}

/// [`process_cwds`] for any `lsof -d` descriptor set (`cwd,txt,mem`: also
/// executables and mapped libraries).
pub fn process_paths(uid: u32, descriptors: &str, budget: Duration) -> Cwds {
    use crate::bounded_output::{LimitedOutput, output_limited};
    let _span = crate::phase_telemetry::span("host_janitor_process_cwds");
    let lsof = Path::new("/usr/sbin/lsof");
    if !lsof.is_file() {
        return Cwds::Unknown("lsof_missing".into());
    }
    let output = output_limited(
        std::process::Command::new(lsof).args([
            "-w",
            "-a",
            "-d",
            descriptors,
            "-u",
            &uid.to_string(),
            "-Fn",
        ]),
        budget,
        8 * 1024 * 1024,
    );
    match output {
        // lsof exits 1 when it could not read some process; what it listed
        // is still a listing.
        Ok(LimitedOutput::Completed(output)) => {
            // Killed part-way, its listing is not one.
            if !matches!(output.status.code(), Some(0 | 1)) {
                return Cwds::Unknown("lsof_ended_early".into());
            }
            let cwds = parse_lsof_cwds(&String::from_utf8_lossy(&output.stdout));
            if cwds.is_empty() {
                Cwds::Unknown("lsof_listed_nothing".into())
            } else {
                Cwds::Known(cwds)
            }
        }
        Ok(LimitedOutput::Deadline) => Cwds::Unknown("lsof_timed_out".into()),
        Ok(LimitedOutput::OutputLimit) => Cwds::Unknown("lsof_output_limit".into()),
        Err(error) => Cwds::Unknown(format!("lsof_failed: {}", error.kind())),
    }
}

/// `n<path>` lines of `lsof -Fn` output.
pub fn parse_lsof_cwds(output: &str) -> Vec<PathBuf> {
    output
        .lines()
        .filter_map(|line| line.strip_prefix('n'))
        .filter(|path| path.starts_with('/'))
        .map(PathBuf::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_janitor::rules::tests::age_hours;

    fn me() -> u32 {
        // SAFETY: geteuid has no preconditions.
        unsafe { libc::geteuid() }
    }

    fn mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn reasons(out: &Discovery) -> Vec<(PathBuf, String)> {
        out.skipped
            .iter()
            .map(|skip| (skip.path.clone(), skip.reason.clone()))
            .collect()
    }

    fn later() -> Instant {
        Instant::now() + Duration::from_secs(60)
    }

    fn scratchpad(agent: &Path, id: &str, hours_old: u64) -> PathBuf {
        let pad = agent.join("s").join(id);
        std::fs::create_dir_all(pad.join("scratchpad")).unwrap();
        std::fs::write(pad.join("scratchpad/notes.md"), b"notes").unwrap();
        for path in [
            pad.join("scratchpad/notes.md"),
            pad.join("scratchpad"),
            pad.clone(),
        ] {
            age_hours(&path, hours_old);
        }
        pad
    }

    #[test]
    fn idle_time_per_tier_decides_and_a_recent_file_keeps_the_scratchpad() {
        let tmp = tempfile::tempdir().unwrap();
        let agent = tmp.path().join("claude-501");
        let idle = scratchpad(&agent, "100", 80);
        let recent = scratchpad(&agent, "200", 20);
        let fresh = scratchpad(&agent, "300", 5);
        let now = crate::storage_ledger::now_ms();
        let cwds = Cwds::Known(vec![PathBuf::from("/")]);
        let names = |idle_hours| {
            let mut out = Discovery::default();
            discover(&agent, me(), idle_hours, now, later(), &cwds, &[], &mut out);
            out.candidates
                .iter()
                .map(|candidate| candidate.path.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(72), vec![idle.clone()]);
        assert_eq!(names(12), vec![idle.clone(), recent.clone()]);
        assert_eq!(names(3), vec![idle, recent, fresh.clone()]);
        std::fs::write(fresh.join("scratchpad/new.txt"), b"now").unwrap();
        assert!(!names(3).contains(&fresh), "a file changed now keeps it");
    }

    #[test]
    fn aethyme_owned_content_and_live_scratch_are_never_proposed() {
        let tmp = tempfile::tempdir().unwrap();
        let agent = tmp.path().join("claude-501");
        let with_alias = scratchpad(&agent, "1", 100);
        std::fs::create_dir_all(with_alias.join("deep/ae501")).unwrap();
        let with_session = scratchpad(&agent, "2", 100);
        std::fs::create_dir_all(with_session.join(".aethyme-session-scratch")).unwrap();
        let with_marker = scratchpad(&agent, "3", 100);
        std::fs::write(with_marker.join(".aethyme-scratch-marker"), b"").unwrap();
        let live = scratchpad(&agent, "4", 100);
        std::fs::create_dir_all(agent.join("s/ae501")).unwrap();
        for path in [&with_alias, &with_session, &with_marker] {
            age_hours(path, 100);
        }
        let mut out = Discovery::default();
        discover(
            &agent,
            me(),
            3,
            crate::storage_ledger::now_ms(),
            later(),
            &Cwds::Known(vec![PathBuf::from("/")]),
            &[canonical(&live.join("scratchpad"))],
            &mut out,
        );
        assert!(out.candidates.is_empty(), "{:?}", out.candidates);
        let reasons: Vec<_> = out
            .skipped
            .iter()
            .map(|skip| skip.reason.as_str())
            .collect();
        assert!(reasons.contains(&"aethyme_owned (ae501)"), "{reasons:?}");
        assert!(reasons.contains(&"aethyme_owned (.aethyme-session-scratch)"));
        assert!(reasons.contains(&"aethyme_owned (.aethyme-scratch-marker)"));
        assert!(reasons.contains(&"aethyme_session_scratch"));
        assert_eq!(out.skipped.len(), 5, "the s/ae501 alias container too");
    }

    #[test]
    fn a_process_working_inside_keeps_it_and_unknown_cwds_keep_everything() {
        let tmp = tempfile::tempdir().unwrap();
        let agent = tmp.path().join("claude-501");
        let busy = scratchpad(&agent, "1", 100);
        let idle = scratchpad(&agent, "2", 100);
        let now = crate::storage_ledger::now_ms();
        let cwds = Cwds::Known(vec![canonical(&busy).join("scratchpad")]);
        let mut out = Discovery::default();
        discover(&agent, me(), 72, now, later(), &cwds, &[], &mut out);
        assert_eq!(out.candidates.len(), 1);
        assert_eq!(out.candidates[0].path, idle);
        assert_eq!(out.skipped[0].reason, "process_cwd_inside");
        let mut out = Discovery::default();
        discover(
            &agent,
            me(),
            72,
            now,
            later(),
            &Cwds::Unknown("x".into()),
            &[],
            &mut out,
        );
        assert!(out.candidates.is_empty());
        assert!(
            out.skipped
                .iter()
                .all(|skip| skip.reason == "process_cwds_unknown")
        );
    }

    #[test]
    fn a_linked_scratch_root_or_scratchpad_is_not_walked() {
        let tmp = tempfile::tempdir().unwrap();
        let agent = tmp.path().join("claude-501");
        let elsewhere = tmp.path().join("elsewhere");
        scratchpad(&elsewhere, "1", 100);
        std::fs::create_dir_all(&agent).unwrap();
        std::os::unix::fs::symlink(elsewhere.join("s"), agent.join("s")).unwrap();
        let mut out = Discovery::default();
        let cwds = Cwds::Known(vec![PathBuf::from("/")]);
        discover(
            &agent,
            me(),
            3,
            crate::storage_ledger::now_ms(),
            later(),
            &cwds,
            &[],
            &mut out,
        );
        assert!(out.candidates.is_empty());
        assert_eq!(
            reasons(&out),
            vec![(agent.join("s"), "untrusted_directory (symlink)".into())]
        );
    }

    #[test]
    fn a_linked_agent_temp_root_is_skipped_and_its_target_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let elsewhere = tmp.path().join("victim");
        let pad = scratchpad(&elsewhere, "1", 100);
        let agent = tmp.path().join("claude-501");
        std::os::unix::fs::symlink(&elsewhere, &agent).unwrap();
        let mut out = Discovery::default();
        let cwds = Cwds::Known(vec![PathBuf::from("/")]);
        discover(
            &agent,
            me(),
            3,
            crate::storage_ledger::now_ms(),
            later(),
            &cwds,
            &[],
            &mut out,
        );
        assert!(out.candidates.is_empty());
        assert_eq!(
            reasons(&out),
            vec![(agent.clone(), "untrusted_directory (symlink)".into())]
        );
        assert!(pad.join("scratchpad/notes.md").is_file());
    }

    #[test]
    fn another_users_agent_temp_root_is_skipped() {
        // Real chown needs root: the owner the check expects is injected
        // instead, so this user's directories look like a stranger's.
        let tmp = tempfile::tempdir().unwrap();
        let agent = tmp.path().join("claude-501");
        scratchpad(&agent, "1", 100);
        let stranger = me().wrapping_add(1);
        let mut out = Discovery::default();
        let cwds = Cwds::Known(vec![PathBuf::from("/")]);
        let now = crate::storage_ledger::now_ms();
        discover(&agent, stranger, 3, now, later(), &cwds, &[], &mut out);
        assert!(out.candidates.is_empty());
        assert_eq!(
            reasons(&out),
            vec![(agent.clone(), "untrusted_directory (foreign_owner)".into())]
        );
        let metadata = std::fs::symlink_metadata(&agent).unwrap();
        assert_eq!(
            directory_distrust(&metadata, stranger),
            Some("foreign_owner")
        );
        assert_eq!(directory_distrust(&metadata, me()), None);
    }

    #[test]
    fn group_or_world_writable_directories_are_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let agent = tmp.path().join("claude-501");
        let shared = scratchpad(&agent, "1", 100);
        let kept = scratchpad(&agent, "2", 100);
        let now = crate::storage_ledger::now_ms();
        let cwds = Cwds::Known(vec![PathBuf::from("/")]);
        // A world-writable scratchpad is skipped; its sibling still goes.
        mode(&shared, 0o757);
        age_hours(&shared, 100);
        let mut out = Discovery::default();
        discover(&agent, me(), 3, now, later(), &cwds, &[], &mut out);
        assert_eq!(
            out.candidates
                .iter()
                .map(|c| c.path.clone())
                .collect::<Vec<_>>(),
            vec![kept]
        );
        assert_eq!(
            reasons(&out),
            vec![(
                shared.clone(),
                "untrusted_directory (group_or_world_writable)".into()
            )]
        );
        // A group-writable `s/` skips the whole rule.
        mode(&agent.join("s"), 0o775);
        let mut out = Discovery::default();
        discover(&agent, me(), 3, now, later(), &cwds, &[], &mut out);
        assert!(out.candidates.is_empty());
        assert_eq!(
            reasons(&out),
            vec![(
                agent.join("s"),
                "untrusted_directory (group_or_world_writable)".into()
            )]
        );
    }

    #[test]
    fn a_linked_scratchpad_inside_s_is_neither_walked_nor_judged_removable() {
        let tmp = tempfile::tempdir().unwrap();
        let victim = scratchpad(&tmp.path().join("victim"), "9", 100);
        let agent = tmp.path().join("claude-501");
        std::fs::create_dir_all(agent.join("s")).unwrap();
        let link = agent.join("s/9");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        let now = crate::storage_ledger::now_ms();
        let cwds = Cwds::Known(vec![PathBuf::from("/")]);
        let mut out = Discovery::default();
        discover(&agent, me(), 3, now, later(), &cwds, &[], &mut out);
        assert!(out.candidates.is_empty());
        // Swapped in after discovery, the re-check before rename refuses it.
        assert_eq!(
            judge(&agent, &link, me(), 3, now, later(), &cwds, &[]).err(),
            Some("untrusted_directory (symlink)".into())
        );
        assert!(victim.join("scratchpad/notes.md").is_file());
    }

    #[test]
    fn lsof_field_output_parses_to_paths() {
        let output = "p123\nfcwd\nn/Users/me/repo\np456\nfcwd\nn/private/tmp/claude-501/s/9\n";
        assert_eq!(
            parse_lsof_cwds(output),
            vec![
                PathBuf::from("/Users/me/repo"),
                PathBuf::from("/private/tmp/claude-501/s/9")
            ]
        );
    }
}
