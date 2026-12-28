//! Package-manager garbage collection and the critical notification: each a
//! bounded child process (own process group, a timeout no longer than what
//! is left of the pass budget, capped output), never retried.

use super::policy::Tier;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

mod bounded_run;
mod notification;
mod step_removal;
mod tool_path;

pub use bounded_run::run_bounded;
pub use bounded_run::run_bounded_in;
#[cfg(test)]
pub use notification::applescript_string;
pub use notification::notification_text;
pub use notification::notify;
pub(crate) use notification::notify_titled;
pub use step_removal::run_steps;
pub use tool_path::resolve;
pub use tool_path::search_path;
pub use tool_path::steps_for;

/// One package-manager GC command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolStep {
    pub name: &'static str,
    pub program: &'static str,
    pub args: &'static [&'static str],
    pub timeout: Duration,
    /// The mildest tier that runs it; tier 0 steps run with the daily
    /// routine only.
    pub tier: Tier,
}

/// The legacy script's package-manager steps, in its order.
pub const STEPS: &[ToolStep] = &[
    ToolStep {
        name: "brew_cleanup",
        program: "brew",
        args: &["cleanup", "--prune=14", "-q"],
        timeout: Duration::from_secs(300),
        tier: Tier::Routine,
    },
    ToolStep {
        name: "npm_cache_verify",
        program: "npm",
        args: &["cache", "verify"],
        timeout: Duration::from_secs(180),
        tier: Tier::Routine,
    },
    ToolStep {
        name: "simctl_delete_unavailable",
        program: "xcrun",
        args: &["simctl", "delete", "unavailable"],
        timeout: Duration::from_secs(120),
        tier: Tier::Routine,
    },
    ToolStep {
        name: "pip_cache_purge",
        program: "pip3",
        args: &["cache", "purge"],
        timeout: Duration::from_secs(120),
        tier: Tier::Low,
    },
    ToolStep {
        name: "go_clean_cache",
        program: "go",
        args: &["clean", "-cache"],
        timeout: Duration::from_secs(300),
        tier: Tier::Low,
    },
];

/// What one step did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolReport {
    pub step: String,
    /// `would_run`, `ok`, `failed`, `timed_out`, `output_limit`,
    /// `not_installed`, `skipped_budget` or `spawn_failed`.
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub elapsed_ms: u64,
    /// Free space gained on the volume across the step (approximate: other
    /// writers move it too).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_gained_bytes: Option<u64>,
}

/// Runs one resolved tool; tests replace it.
pub type Runner<'a> = dyn FnMut(&Path, &[&str], Duration) -> String + 'a;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routine_steps_run_daily_and_escalation_steps_under_pressure() {
        let names = |tier, routine| -> Vec<&str> {
            steps_for(tier, routine)
                .iter()
                .map(|step| step.name)
                .collect()
        };
        assert_eq!(
            names(Tier::Routine, true),
            vec![
                "brew_cleanup",
                "npm_cache_verify",
                "simctl_delete_unavailable"
            ]
        );
        assert!(names(Tier::Routine, false).is_empty());
        assert_eq!(
            names(Tier::Low, false),
            vec!["pip_cache_purge", "go_clean_cache"]
        );
        assert_eq!(names(Tier::Critical, true).len(), 5);
    }

    #[test]
    fn steps_are_resolved_dry_listed_bounded_and_never_run_past_the_budget() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for name in ["brew", "npm"] {
            std::fs::write(bin.join(name), "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755))
                .unwrap();
        }
        let path = vec![bin.clone()];
        let steps = steps_for(Tier::Routine, true);
        let mut calls = Vec::new();
        let later = Instant::now() + Duration::from_secs(3600);
        let reports = run_steps(
            &steps,
            &path,
            true,
            later,
            &mut || Some(0),
            &mut |p, _, _| {
                calls.push(p.to_path_buf());
                "ok".into()
            },
        );
        assert!(calls.is_empty(), "a dry run spawns nothing");
        let outcomes: Vec<_> = reports.iter().map(|r| r.outcome.as_str()).collect();
        assert_eq!(outcomes, vec!["would_run", "would_run", "not_installed"]);

        let mut free = 100;
        let mut timeouts = Vec::new();
        let reports = run_steps(
            &steps,
            &path,
            false,
            later,
            &mut || {
                free += 50;
                Some(free)
            },
            &mut |_, _, timeout| {
                timeouts.push(timeout);
                "failed:3".into()
            },
        );
        assert_eq!(reports[0].outcome, "failed");
        assert_eq!(reports[0].exit_code, Some(3));
        assert_eq!(reports[0].free_gained_bytes, Some(50));
        assert_eq!(
            timeouts,
            vec![Duration::from_secs(300), Duration::from_secs(180)]
        );

        let reports = run_steps(
            &steps,
            &path,
            false,
            Instant::now(),
            &mut || None,
            &mut |_, _, _| panic!("no time left: nothing may run"),
        );
        assert_eq!(reports[0].outcome, "skipped_budget");
    }

    #[test]
    fn notification_text_is_escaped_for_applescript() {
        let text = notification_text(
            Some(5 * 1024 * 1024 * 1024),
            &[("Caches \"x\"".into(), 1 << 30)],
        );
        assert!(text.starts_with("Only 5.0 GB free"));
        let quoted = applescript_string(&format!("{text}\n\\"));
        assert!(quoted.contains("\\\"x\\\""));
        assert!(quoted.ends_with("\\\\\""));
        assert!(!quoted.contains('\n'));
    }
}
