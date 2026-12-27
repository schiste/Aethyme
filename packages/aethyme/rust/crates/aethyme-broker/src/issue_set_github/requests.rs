//! Reading and writing through `gh`.

use super::*;

impl GithubIssueSet<'_> {
    pub(super) fn read(&self, path: &str) -> Result<Value, String> {
        let output = crate::operations::github_command()
            .args(["api", "--hostname", "github.com", path])
            .output()
            .map_err(|error| format!("cannot run GitHub client: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "GitHub read failed: {}",
                crate::text_redaction::redact_secrets(&String::from_utf8_lossy(&output.stderr))
            ));
        }
        if output.stdout.len() > 16 * 1024 * 1024 {
            return Err("GitHub response exceeded 16 MiB".into());
        }
        serde_json::from_slice(&output.stdout)
            .map_err(|error| format!("invalid GitHub response: {error}"))
    }

    /// Fetch all pages or fail closed rather than treat an incomplete search
    /// as proof that a marker or relationship does not exist.
    pub(super) fn list(&self, path: &str) -> Result<Vec<Value>, String> {
        let mut result = Vec::new();
        let mut total_bytes = 0usize;
        let separator = if path.contains('?') { '&' } else { '?' };
        for page in 1..=100 {
            let values = self.read(&format!("{path}{separator}per_page=100&page={page}"))?;
            let values = values
                .as_array()
                .ok_or("GitHub returned a non-array page")?;
            total_bytes = total_bytes
                .saturating_add(serde_json::to_vec(values).map_err(|e| e.to_string())?.len());
            if total_bytes > 32 * 1024 * 1024 {
                return Err("GitHub pages exceeded the 32 MiB safety limit".into());
            }
            result.extend(values.iter().cloned());
            if values.len() < 100 {
                return Ok(result);
            }
        }
        Err("GitHub pagination exceeded 100 pages; cannot prove the result is complete".into())
    }

    /// A 404 on the relationship endpoint, after both issues have been
    /// verified readable, means native relationships are unavailable to this
    /// caller. Other errors and incomplete pagination must remain failures.
    pub(super) fn relationship_list(&self, path: &str) -> Result<Option<Vec<Value>>, String> {
        let mut result = Vec::new();
        let mut total_bytes = 0usize;
        for page in 1..=100 {
            let endpoint = format!("{path}?per_page=100&page={page}");
            let output = crate::operations::github_command()
                .args(["api", "--hostname", "github.com", "--include", &endpoint])
                .output()
                .map_err(|error| format!("cannot run GitHub client: {error}"))?;
            if output.stdout.len() > 16 * 1024 * 1024 {
                return Err("GitHub response exceeded 16 MiB".into());
            }
            let response =
                std::str::from_utf8(&output.stdout).map_err(|_| "GitHub response is not UTF-8")?;
            let status = response
                .lines()
                .next()
                .and_then(|line| {
                    let mut words = line.split_whitespace();
                    let version = words.next()?;
                    if !version.starts_with("HTTP/") {
                        return None;
                    }
                    words.next()?.parse::<u16>().ok()
                })
                .ok_or("GitHub response omitted HTTP status")?;
            if status == 404 && page == 1 {
                return Ok(None);
            }
            if !output.status.success() || status != 200 {
                return Err(format!(
                    "GitHub relationship read failed (HTTP {status}): {}",
                    crate::text_redaction::redact_secrets(&String::from_utf8_lossy(&output.stderr))
                ));
            }
            let body = response
                .split_once("\r\n\r\n")
                .or_else(|| response.split_once("\n\n"))
                .map(|(_, body)| body)
                .ok_or("GitHub response omitted header terminator")?;
            let values: Vec<Value> = serde_json::from_str(body)
                .map_err(|error| format!("invalid GitHub relationship response: {error}"))?;
            total_bytes = total_bytes.saturating_add(body.len());
            if total_bytes > 32 * 1024 * 1024 {
                return Err("GitHub pages exceeded the 32 MiB safety limit".into());
            }
            let done = values.len() < 100;
            result.extend(values);
            if done {
                return Ok(Some(result));
            }
        }
        Err("GitHub pagination exceeded 100 pages; cannot prove the result is complete".into())
    }

    pub(super) fn write(&mut self, args: Vec<String>, scope: &str) -> Result<String, String> {
        let report = self
            .broker
            .run_coordinated_operation(crate::CoordinatedCommand {
                session_id: self.session_id,
                provider: crate::OperationProvider::Github,
                repository: Some(self.repository.clone()),
                resolved_target: None,
                scope: Some(scope.into()),
                declared_effect: Some(crate::OperationEffect::Write),
                destructive_confirmed: false,
                cross_session: None,
                ref_write_acknowledged: false,
                authorization_reason: Some(self.reason.clone()),
                args,
            })
            .map_err(|error| error.to_string())?;
        if let Some(recovery) = report.unknown_outcome_recovery() {
            return Err(recovery.to_string());
        }
        if !report.command_success {
            return Err(format!(
                "GitHub operation {} failed: {}",
                report.operation.id,
                report.stderr.trim()
            ));
        }
        Ok(report.stdout)
    }
}
