//! The review a push runs.

use super::*;

/// `[review] run_on_push`: run one review for the pushed pull request.
///
/// The review is the same `broker advanced review run --from-provider` a tick
/// performs, started as its own process so a slow provider cannot hold the
/// push: past `run_on_push_budget_secs` the push returns and the run carries
/// on in the background, logging to `.aethyme/logs/`. It is never killed,
/// because a coordinated write cut in half would leave an outcome nobody can
/// vouch for. Failure is reported, never fatal: the push already happened.
pub(in super::super) fn review_on_push(
    main_root: &std::path::Path,
    report: &crate::SessionPushReport,
) -> Option<serde_json::Value> {
    let program = std::env::var_os("AETHYME_BIN")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_exe().ok());
    review_on_push_with(program, main_root, report)
}

pub(super) fn review_on_push_with(
    program: Option<std::path::PathBuf>,
    main_root: &std::path::Path,
    report: &crate::SessionPushReport,
) -> Option<serde_json::Value> {
    // Where the time goes: `_policy` reading `[review]`, `_child_start`
    // starting the review process, `_child_wait` the run itself, whose own
    // metric row (`review run`) splits it into `review_run_*` phases.
    let loaded = {
        let _span = crate::phase_telemetry::span("review_on_push_policy");
        crate::ReviewPolicy::load(main_root)
    };
    let policy = match loaded {
        Ok(policy) if policy.run_on_push => policy,
        Ok(_) => return None,
        Err(error) => {
            return Some(review_on_push_failure(
                report,
                None,
                &format!("cannot read [review]: {error}"),
            ));
        }
    };
    let Some(pr) = &report.pr else {
        return Some(serde_json::json!({
            "performed": false,
            "skipped": "no open pull request for this branch",
        }));
    };
    if pr.draft {
        return Some(serde_json::json!({
            "performed": false,
            "pull_request": pr.number,
            "skipped": "the pull request is a draft",
        }));
    }
    let Some(program) = program else {
        return Some(review_on_push_failure(
            report,
            Some(pr.number),
            "cannot locate the aethyme executable",
        ));
    };
    let logs = main_root.join(".aethyme/logs");
    let log_path = logs.join(format!("review-on-push-pr{}.log", pr.number));
    let log = std::fs::create_dir_all(&logs)
        .and_then(|()| std::fs::File::create(&log_path))
        .and_then(|file| Ok((file.try_clone()?, file)));
    let Ok((stdout, stderr)) = log else {
        return Some(review_on_push_failure(
            report,
            Some(pr.number),
            &format!("cannot write {}", log_path.display()),
        ));
    };
    let child = {
        let _span = crate::phase_telemetry::span("review_on_push_child_start");
        std::process::Command::new(&program)
            .args(review_run_args(report, pr.number))
            .current_dir(main_root)
            .stdin(std::process::Stdio::null())
            .stdout(stdout)
            .stderr(stderr)
            .spawn()
    };
    let mut child = match child {
        Ok(child) => child,
        Err(error) => {
            return Some(review_on_push_failure(
                report,
                Some(pr.number),
                &format!("cannot start the review run: {error}"),
            ));
        }
    };
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(policy.run_on_push_budget_secs);
    let waiting = crate::phase_telemetry::span("review_on_push_child_wait");
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Ok(None) => break None,
            Err(error) => {
                return Some(review_on_push_failure(
                    report,
                    Some(pr.number),
                    &format!("cannot wait for the review run: {error}"),
                ));
            }
        }
    };
    drop(waiting);
    let output = std::fs::read_to_string(&log_path).unwrap_or_default();
    match status {
        None => Some(review_on_push_failure(
            report,
            Some(pr.number),
            &format!(
                "the review run is still going after {}s; it continues in the background, \
                 logging to {}",
                policy.run_on_push_budget_secs,
                log_path.display()
            ),
        )),
        Some(status) if status.success() => {
            let run = serde_json::from_str::<serde_json::Value>(&output).unwrap_or_default();
            Some(serde_json::json!({
                "performed": true,
                "pull_request": pr.number,
                "actions": run["performed"].clone(),
                "rule_comments": run["rule_comments"].clone(),
                "decisions": run["decisions"].clone(),
            }))
        }
        Some(status) => {
            let tail: Vec<&str> = output.lines().rev().take(5).collect();
            let tail: Vec<&str> = tail.into_iter().rev().collect();
            Some(review_on_push_failure(
                report,
                Some(pr.number),
                &format!("the review run exited with {status}: {}", tail.join(" | ")),
            ))
        }
    }
}

pub(super) fn review_run_args(report: &crate::SessionPushReport, pull_request: i64) -> Vec<String> {
    vec![
        "broker".into(),
        "advanced".into(),
        "review".into(),
        "run".into(),
        "--session".into(),
        report.session_id.to_string(),
        "--repo".into(),
        report.repository.clone(),
        "--pr".into(),
        pull_request.to_string(),
        "--from-provider".into(),
        "--head".into(),
        report.pushed_oid.clone(),
        "--json".into(),
    ]
}

/// A failed or unfinished review run on push: printed as a warning with the
/// exact command to rerun it, and returned for `push --json`.
fn review_on_push_failure(
    report: &crate::SessionPushReport,
    pull_request: Option<i64>,
    error: &str,
) -> serde_json::Value {
    let rerun = pull_request.map(|pr| {
        let args = review_run_args(report, pr)
            .iter()
            .filter(|arg| *arg != "--json")
            .map(|arg| crate::broker::shell_quote(arg))
            .collect::<Vec<_>>()
            .join(" ");
        format!("aethyme {args}")
    });
    eprintln!(
        "warning: review run on push did not complete: {error}{}",
        rerun
            .as_deref()
            .map(|command| format!(". Rerun: {command}"))
            .unwrap_or_default()
    );
    serde_json::json!({
        "performed": false,
        "pull_request": pull_request,
        "error": error,
        "rerun": rerun,
    })
}
