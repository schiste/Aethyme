//! The commits a registration names, and which of them no ref holds.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use super::Dead;
use crate::ref_backlog::run_git;

/// Every object id the registration alone may keep: its `HEAD`, `ORIG_HEAD`,
/// both sides of its reflog and its per-worktree refs.
pub(super) fn named_by(
    main_root: &Path,
    dead: &Dead,
    budget: Duration,
) -> Result<BTreeSet<String>, &'static str> {
    let mut named = dead.head.iter().cloned().collect::<BTreeSet<_>>();
    for file in ["ORIG_HEAD", "logs/HEAD"] {
        match std::fs::read(dead.registration.join(file)) {
            Ok(bytes) => {
                for line in String::from_utf8_lossy(&bytes).lines() {
                    named.extend(line.split_whitespace().take(2).map(str::to_string));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("registration_unreadable"),
        }
    }
    let git_dir = format!(
        "--git-dir={}",
        dead.registration
            .to_str()
            .ok_or("registration_unreadable")?
    );
    let refs = run_git(
        main_root,
        &[
            &git_dir,
            "for-each-ref",
            "--format=%(objectname)",
            "refs/bisect/",
            "refs/worktree/",
            "refs/rewritten/",
        ],
        None,
        budget,
    )
    .map_err(|_| "registration_unreadable")?;
    named.extend(
        String::from_utf8_lossy(&refs.stdout)
            .lines()
            .map(str::to_string),
    );
    named.retain(|id| {
        matches!(id.len(), 40 | 64)
            && id.bytes().all(|byte| byte.is_ascii_hexdigit())
            && id.bytes().any(|byte| byte != b'0')
    });
    Ok(named)
}

/// Those of `named` that still exist as commits and that no ref reaches. A
/// worktree's `HEAD` is not a ref here, so the registration never vouches for
/// its own commit.
pub(super) fn on_no_ref(
    main_root: &Path,
    named: &BTreeSet<String>,
    budget: Duration,
) -> Result<BTreeSet<String>, String> {
    let _span = crate::phase_telemetry::span("dead_worktree_registrations_containment");
    if named.is_empty() {
        return Ok(BTreeSet::new());
    }
    let lines = |ids: &BTreeSet<String>| ids.iter().map(|id| format!("{id}\n")).collect::<String>();
    let typed = run_git(
        main_root,
        &["cat-file", "--batch-check=%(objectname) %(objecttype)"],
        Some(lines(named).as_bytes()),
        budget,
    )?;
    let commits = String::from_utf8_lossy(&typed.stdout)
        .lines()
        .filter_map(|line| line.strip_suffix(" commit"))
        .map(str::to_string)
        .collect::<BTreeSet<_>>();
    if commits.is_empty() {
        return Ok(commits);
    }
    let unreached = run_git(
        main_root,
        &["rev-list", "--stdin", "--not", "--glob=refs/*"],
        Some(lines(&commits).as_bytes()),
        budget,
    )?;
    Ok(String::from_utf8_lossy(&unreached.stdout)
        .lines()
        .filter(|id| commits.contains(*id))
        .map(str::to_string)
        .collect())
}
