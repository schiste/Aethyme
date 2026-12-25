//! The `gh` calls of the chain reader.

use super::*;

impl ChainClock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

impl GhChainReader {
    pub(super) fn gh(&self, args: &[&str]) -> Result<serde_json::Value, String> {
        let output = Command::new("gh")
            .args(args)
            .output()
            .map_err(|error| format!("cannot run gh: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "gh {} exited {}: {}",
                args.join(" "),
                output.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        serde_json::from_slice(&output.stdout)
            .map_err(|error| format!("gh {} returned invalid JSON: {error}", args.join(" ")))
    }

    pub(super) fn runs(value: &serde_json::Value, key: &str, time_field: &str) -> Vec<RunState> {
        value[key]
            .as_array()
            .map(|runs| {
                runs.iter()
                    .map(|run| RunState {
                        name: run["name"].as_str().unwrap_or_default().to_string(),
                        status: run["status"].as_str().unwrap_or_default().to_string(),
                        conclusion: run["conclusion"].as_str().map(str::to_string),
                        started_at: run[time_field].as_str().unwrap_or_default().to_string(),
                        id: run["id"].as_u64().unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}
