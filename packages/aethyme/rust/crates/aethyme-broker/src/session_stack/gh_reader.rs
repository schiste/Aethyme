//! The `gh` pull-request reader.

use super::*;

impl GhCliPullRequestReader {
    pub(super) fn run(args: &[String]) -> Result<String, String> {
        let mut command = std::process::Command::new("gh");
        command.args(args);
        match crate::bounded_output::output_limited(
            &mut command,
            std::time::Duration::from_secs(20),
            4 * 1024 * 1024,
        ) {
            Ok(crate::bounded_output::LimitedOutput::Completed(output))
                if output.status.success() =>
            {
                Ok(String::from_utf8_lossy(&output.stdout).into_owned())
            }
            Ok(crate::bounded_output::LimitedOutput::Completed(output)) => Err(format!(
                "gh {} failed: {}",
                args.first().map(String::as_str).unwrap_or_default(),
                String::from_utf8_lossy(&output.stderr)
                    .lines()
                    .next()
                    .unwrap_or("no error text")
            )),
            Ok(crate::bounded_output::LimitedOutput::Deadline) => {
                Err("gh pull request read exceeded its 20-second deadline".into())
            }
            Ok(crate::bounded_output::LimitedOutput::OutputLimit) => {
                Err("gh pull request read exceeded its output budget".into())
            }
            Err(error) => Err(format!("gh could not run: {error}")),
        }
    }

    pub(super) fn list(
        repository: &str,
        selector: [&str; 2],
        state: &str,
        limit: usize,
    ) -> Vec<String> {
        [
            "pr",
            "list",
            "--repo",
            repository,
            selector[0],
            selector[1],
            "--state",
            state,
            "--limit",
            &limit.to_string(),
            "--json",
            PR_FIELDS,
        ]
        .iter()
        .map(|arg| (*arg).to_string())
        .collect()
    }
}
