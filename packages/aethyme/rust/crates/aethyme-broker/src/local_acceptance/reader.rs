//! Reading the provider through its API.

use super::*;

pub(super) struct NativeReader {
    pub(super) deadline: Instant,
}

impl NativeReader {
    pub(super) fn api(
        &self,
        repository: &str,
        suffix: &str,
    ) -> Result<serde_json::Value, AcceptanceError> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(AcceptanceError::Unavailable);
        }
        let mut cmd = std::process::Command::new("gh");
        cmd.args([
            "api",
            "--hostname",
            "github.com",
            "--method",
            "GET",
            &format!("repos/{repository}/{suffix}"),
        ])
        .env_remove("GH_REPO")
        .env_remove("GH_HOST")
        .env_remove("GH_DEBUG");
        let output = crate::bounded_output::output_within(&mut cmd, remaining)?
            .ok_or(AcceptanceError::Unavailable)?;
        if !output.status.success() || output.stdout.len() > 4 * 1024 * 1024 {
            return Err(AcceptanceError::Unavailable);
        }
        Ok(serde_json::from_slice(&output.stdout)?)
    }

    pub(super) fn pages(
        &self,
        repo: &str,
        suffix: &str,
        key: Option<&str>,
    ) -> Result<Vec<serde_json::Value>, AcceptanceError> {
        let mut all = Vec::new();
        for page in 1..=16 {
            let join = if suffix.contains('?') { '&' } else { '?' };
            let value = self.api(repo, &format!("{suffix}{join}per_page=100&page={page}"))?;
            let array = key
                .map_or(Some(&value), |k| value.get(k))
                .and_then(serde_json::Value::as_array)
                .ok_or(AcceptanceError::Unavailable)?;
            all.extend(array.iter().cloned());
            if array.len() < 100 {
                return Ok(all);
            }
        }
        Err(AcceptanceError::Unavailable)
    }
}

pub(super) fn str_at<'a>(v: &'a serde_json::Value, path: &str) -> Result<&'a str, AcceptanceError> {
    v.pointer(path)
        .and_then(serde_json::Value::as_str)
        .ok_or(AcceptanceError::Unavailable)
}

pub(super) fn pr_subject(
    pr: &serde_json::Value,
    repo: &str,
    number: u64,
    head: &str,
    base: &str,
) -> Result<(), AcceptanceError> {
    if pr["number"].as_u64() != Some(number)
        || !str_at(pr, "/base/repo/full_name")?.eq_ignore_ascii_case(repo)
        || str_at(pr, "/base/ref")? != base
        || str_at(pr, "/head/sha")? != head
    {
        return Err(invalid("exact provider repository/PR/head/base"));
    }
    Ok(())
}
