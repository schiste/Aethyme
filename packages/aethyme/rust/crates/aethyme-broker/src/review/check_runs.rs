//! Evidence read from check runs.

use super::*;

pub(super) fn load_check_run_evidence(
    cwd: &Path,
    repository: &str,
    head_sha: &str,
    check_name: &str,
    app_slug: &str,
) -> Result<ReviewSatisfactionEvidence, BrokerOpError> {
    let endpoint = format!(
        "repos/{repository}/commits/{head_sha}/check-runs?check_name={}&filter=latest&per_page=100",
        percent_encode_query(check_name)
    );
    let output = Command::new("gh")
        .args([
            "api",
            "--method",
            "GET",
            "-H",
            "Accept: application/vnd.github+json",
            &endpoint,
        ])
        .current_dir(cwd)
        .output()
        .map_err(|_| BrokerOpError::ReviewLifecycle {
            reason: "GitHub check-run review evidence is unavailable".into(),
        })?;
    if !output.status.success() {
        return review_error(
            "GitHub check-run review evidence is unavailable; no transition was attempted",
        );
    }
    let value: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|_| BrokerOpError::ReviewLifecycle {
            reason: "GitHub returned invalid check-run review evidence".into(),
        })?;
    parse_check_run_evidence(&value, head_sha, check_name, app_slug)
}

pub(super) fn parse_check_run_evidence(
    value: &serde_json::Value,
    head_sha: &str,
    check_name: &str,
    app_slug: &str,
) -> Result<ReviewSatisfactionEvidence, BrokerOpError> {
    let total_count = value
        .get("total_count")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| BrokerOpError::ReviewLifecycle {
            reason: "GitHub check-run evidence omitted total_count".into(),
        })?;
    let runs = value
        .get("check_runs")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| BrokerOpError::ReviewLifecycle {
            reason: "GitHub check-run evidence omitted check_runs".into(),
        })?;
    if total_count > runs.len() as u64 {
        return review_error("GitHub check-run evidence was truncated; refusing partial evidence");
    }
    let selected = runs
        .iter()
        .filter(|run| {
            run.get("name").and_then(serde_json::Value::as_str) == Some(check_name)
                && run.get("head_sha").and_then(serde_json::Value::as_str) == Some(head_sha)
                && run
                    .get("app")
                    .and_then(|app| app.get("slug"))
                    .and_then(serde_json::Value::as_str)
                    == Some(app_slug)
        })
        .max_by_key(|run| {
            run.get("id")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
        });
    let check_run_id = selected.and_then(|run| run.get("id")?.as_u64());
    let status = selected
        .and_then(|run| run.get("status"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let conclusion = selected
        .and_then(|run| run.get("conclusion"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    Ok(ReviewSatisfactionEvidence::GithubCheckRun {
        satisfied: status.as_deref() == Some("completed")
            && conclusion.as_deref() == Some("success"),
        check_name: check_name.into(),
        app_slug: app_slug.into(),
        check_run_id,
        status,
        conclusion,
        head_sha: head_sha.into(),
    })
}

fn percent_encode_query(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}
