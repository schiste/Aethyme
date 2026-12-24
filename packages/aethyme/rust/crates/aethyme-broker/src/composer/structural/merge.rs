//! Running one bounded structural merge.

use super::*;

impl MergirafEngine {
    pub(crate) fn merge(
        &self,
        path: &[u8],
        base: &[u8],
        current: &[u8],
        result: &[u8],
    ) -> Result<EngineMerge, ComposeError> {
        if [base, current, result]
            .iter()
            .any(|bytes| bytes.len() > INPUT_LIMIT)
        {
            return Err(ComposeError::EngineBudget(
                "structural input exceeds 4 MiB".into(),
            ));
        }
        let scratch = tempfile::tempdir_in(self.root.path())
            .map_err(|source| io(self.root.path(), source))?;
        let base_path = scratch.path().join("base.html");
        let current_path = scratch.path().join("current.html");
        let result_path = scratch.path().join("result.html");
        for (file, bytes) in [
            (&base_path, base),
            (&current_path, current),
            (&result_path, result),
        ] {
            std::fs::write(file, bytes).map_err(|source| io(file, source))?;
        }
        let observed = output_limited(
            self.command()
                .args([
                    "merge",
                    "--verbose",
                    "--language",
                    "html",
                    "--allow-parse-errors=false",
                    "--compact=false",
                    "--timeout",
                    "2000",
                    "--base-name",
                    "base",
                    "--left-name",
                    "current",
                    "--right-name",
                    "result",
                ])
                .arg(&base_path)
                .arg(&current_path)
                .arg(&result_path),
            Duration::from_secs(5),
            OUTPUT_LIMIT,
        )
        .map_err(|source| io(&self.executable, source))?;
        let output = match observed {
            LimitedOutput::Completed(output) => output,
            LimitedOutput::Deadline => {
                return Err(ComposeError::EngineBudget(
                    "structural process deadline exhausted".into(),
                ));
            }
            LimitedOutput::OutputLimit => {
                return Err(ComposeError::EngineBudget(
                    "structural process output limit exhausted".into(),
                ));
            }
        };
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        let observation = MergeObservation {
            path: String::from_utf8_lossy(path).into_owned(),
            method: selected_method(&diagnostic),
            timed_fallback: timed_fallback(&diagnostic),
            exit_code: output.status.code(),
            base_sha256: digest(base),
            current_sha256: digest(current),
            result_sha256: digest(result),
            output_sha256: digest(&output.stdout),
            diagnostic_sha256: digest(&output.stderr),
            diagnostic: diagnostic.into_owned(),
        };
        let bytes = match output.status.code() {
            Some(0) if std::str::from_utf8(&output.stdout).is_ok() => Some(output.stdout),
            Some(1) => None,
            _ => {
                return Err(ComposeError::InvalidRequest(
                    "structural process failed or returned non-text output".into(),
                ));
            }
        };
        Ok(EngineMerge { bytes, observation })
    }
}

pub(super) fn receive_tool_bytes(
    receiver: std::sync::mpsc::Receiver<Result<Vec<u8>, std::io::Error>>,
    allowance: Duration,
    path: &Path,
) -> Result<Vec<u8>, ComposeError> {
    receiver
        .recv_timeout(allowance)
        .map_err(|_| {
            ComposeError::InvalidRequest(
                "structural executable acquisition deadline exhausted".into(),
            )
        })?
        .map_err(|source| io(path, source))
}
