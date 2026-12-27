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

use super::rules::{self, Candidate, Discovery, Removal, RuleId, WALK_ENTRY_LIMIT};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod discovery;
mod owned_names;
mod processes;
mod protection_checks;
mod trust_checks;
mod verdict;

pub use discovery::discover;
use owned_names::aethyme_marker;
pub use owned_names::aethyme_owned_name;
pub use owned_names::live_aethyme_scratch;
#[cfg(test)]
pub use processes::parse_lsof_cwds;
pub use processes::process_cwds;
pub use processes::process_paths;
#[cfg(test)]
use protection_checks::canonical;
pub use protection_checks::protected;
#[cfg(test)]
pub use trust_checks::directory_distrust;
pub use trust_checks::untrusted_directory;
pub use trust_checks::untrusted_reason;
pub use verdict::judge;

/// The working directories of this user's processes, or why they are unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cwds {
    Known(Vec<PathBuf>),
    Unknown(String),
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

    /// The command tests accept an lsof that did not answer in time, so this
    /// one proves it is read at all, with time enough for a loaded machine.
    #[cfg(target_os = "macos")]
    #[test]
    fn lsof_lists_the_directory_of_this_process() {
        let here = std::env::current_dir().unwrap().canonicalize().unwrap();
        match process_cwds(me(), std::time::Duration::from_secs(240)) {
            Cwds::Known(cwds) => assert!(cwds.contains(&here), "{here:?} not in {cwds:?}"),
            Cwds::Unknown(why) => panic!("{why}"),
        }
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
