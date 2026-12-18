//! Package-manager garbage collection and the critical notification: each a
//! bounded child process (own process group, a timeout no longer than what
//! is left of the pass budget, capped output), never retried.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::policy::Tier;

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

/// Steps a pass runs: the routine ones only when the daily routine runs,
/// the escalation ones whenever the tier reaches theirs.
pub fn steps_for(tier: Tier, routine: bool) -> Vec<ToolStep> {
    STEPS
        .iter()
        .copied()
        .filter(|step| {
            if step.tier == Tier::Routine {
                routine
            } else {
                tier >= step.tier
            }
        })
        .collect()
}

/// Where tools are looked up: the legacy script's PATH, fixed (a LaunchAgent
/// inherits almost no environment).
pub fn search_path(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".volta/bin"),
        home.join(".cargo/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/bin"),
        PathBuf::from("/bin"),
    ]
}

pub fn resolve(program: &str, path: &[PathBuf]) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt as _;
    path.iter().map(|dir| dir.join(program)).find(|candidate| {
        std::fs::metadata(candidate)
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    })
}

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

/// The production runner: own process group, bounded, 4 MiB of output (a
/// `gc sweep` report is printed after its work, and must not end it).
pub fn run_bounded(program: &Path, args: &[&str], timeout: Duration, home: &Path) -> String {
    run_bounded_in(program, args, timeout, home, None)
}

/// [`run_bounded`] with `directory` as the child's working directory.
pub fn run_bounded_in(
    program: &Path,
    args: &[&str],
    timeout: Duration,
    home: &Path,
    directory: Option<&Path>,
) -> String {
    use crate::bounded_output::{LimitedOutput, output_limited_in_owned_group};
    let path = std::env::join_paths(search_path(home)).unwrap_or_default();
    let mut command = Command::new(program);
    command.args(args).env("PATH", path).env("HOME", home);
    if let Some(directory) = directory {
        command.current_dir(directory);
    }
    match output_limited_in_owned_group(&mut command, timeout, 4 * 1024 * 1024) {
        Ok(LimitedOutput::Completed(output)) if output.status.success() => "ok".into(),
        Ok(LimitedOutput::Completed(output)) => {
            format!("failed:{}", output.status.code().unwrap_or(-1))
        }
        Ok(LimitedOutput::Deadline) => "timed_out".into(),
        Ok(LimitedOutput::OutputLimit) => "output_limit".into(),
        Err(_) => "spawn_failed".into(),
    }
}

/// Run (or, dry, list) `steps` within `deadline`.
pub fn run_steps(
    steps: &[ToolStep],
    path: &[PathBuf],
    dry_run: bool,
    deadline: Instant,
    free: &mut dyn FnMut() -> Option<u64>,
    runner: &mut Runner<'_>,
) -> Vec<ToolReport> {
    let _span = crate::phase_telemetry::span("host_janitor_tool_gc");
    let mut reports = Vec::new();
    for step in steps {
        let mut report = ToolReport {
            step: step.name.to_string(),
            outcome: String::new(),
            exit_code: None,
            elapsed_ms: 0,
            free_gained_bytes: None,
        };
        let Some(program) = resolve(step.program, path) else {
            report.outcome = "not_installed".into();
            reports.push(report);
            continue;
        };
        if dry_run {
            report.outcome = "would_run".into();
            reports.push(report);
            continue;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left < Duration::from_secs(5) {
            report.outcome = "skipped_budget".into();
            reports.push(report);
            continue;
        }
        let before = free();
        let started = Instant::now();
        let outcome = runner(&program, step.args, step.timeout.min(left));
        report.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        if let Some(code) = outcome.strip_prefix("failed:") {
            report.exit_code = code.parse().ok();
            report.outcome = "failed".into();
        } else {
            report.outcome = outcome;
        }
        report.free_gained_bytes = match (before, free()) {
            (Some(before), Some(after)) => Some(after.saturating_sub(before)),
            _ => None,
        };
        reports.push(report);
    }
    reports
}

/// The notification text: one line, the free space and the largest
/// consumers by name.
pub fn notification_text(free_bytes: Option<u64>, top: &[(String, u64)]) -> String {
    let gib = |bytes: u64| bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    let free = free_bytes.map_or("unknown".to_string(), |bytes| {
        format!("{:.1} GB", gib(bytes))
    });
    let largest: Vec<String> = top
        .iter()
        .take(3)
        .map(|(name, bytes)| format!("{name} {:.1} GB", gib(*bytes)))
        .collect();
    let mut text = format!("Only {free} free after cleanup.");
    if !largest.is_empty() {
        text.push_str(&format!(" Largest: {}.", largest.join(", ")));
    }
    text.push_str(" See: aethyme storage janitor status");
    text
}

/// AppleScript string literal: quotes and backslashes escaped, control
/// characters dropped.
pub fn applescript_string(text: &str) -> String {
    let mut quoted = String::from("\"");
    for character in text.chars().filter(|c| !c.is_control()) {
        if matches!(character, '"' | '\\') {
            quoted.push('\\');
        }
        quoted.push(character);
    }
    quoted.push('"');
    quoted
}

/// Best-effort desktop notification through `osascript` (a LaunchAgent runs
/// in the GUI session), bounded to 10 seconds. True when it was shown.
pub fn notify(text: &str) -> bool {
    use crate::bounded_output::{LimitedOutput, output_limited};
    let _span = crate::phase_telemetry::span("host_janitor_notify");
    let script = format!(
        "display notification {} with title \"Disk almost full\"",
        applescript_string(text)
    );
    matches!(
        output_limited(
            Command::new("/usr/bin/osascript").args(["-e", &script]),
            Duration::from_secs(10),
            16 * 1024,
        ),
        Ok(LimitedOutput::Completed(output)) if output.status.success()
    )
}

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
