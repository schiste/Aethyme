//! Capturing the execution profile.

use super::*;

impl ExecutionProfile {
    pub(crate) fn capture(gate_cwd: &Path, subprocess_path: Option<&OsStr>) -> Self {
        let mut environment = BTreeMap::new();
        for key in ENVIRONMENT_KEYS {
            let value = if *key == "PATH" {
                subprocess_path
                    .map(|path| path.as_encoded_bytes().to_vec())
                    .or_else(|| {
                        std::env::var_os("PATH")
                            .map(|path| path.as_os_str().as_encoded_bytes().to_vec())
                    })
            } else {
                std::env::var_os(key).map(|value| value.as_os_str().as_encoded_bytes().to_vec())
            };
            environment.insert((*key).to_string(), value);
        }

        // Probes are independent and bounded. Running them together limits
        // the added wall time to one probe budget. A missing optional tool is
        // a stable part of the profile; a timeout, output overflow, or other
        // spawn failure makes this run ineligible for cache reuse.
        let recorder = crate::phase_telemetry::active();
        let tool_results = std::thread::scope(|scope| {
            let handles = TOOL_PROBES
                .iter()
                .map(|probe| {
                    let recorder = recorder.clone();
                    scope.spawn(move || {
                        let _record = recorder.map(crate::phase_telemetry::install);
                        (
                            probe.name.to_string(),
                            probe_version(probe, gate_cwd, subprocess_path),
                        )
                    })
                })
                .collect::<Vec<_>>();
            handles
                .into_iter()
                .map(|handle| {
                    handle.join().unwrap_or_else(|_| {
                        (
                            "probe-panic".to_string(),
                            ProbeObservation {
                                result: Err("version probe panicked".to_string()),
                                writers_quiescent: false,
                            },
                        )
                    })
                })
                .collect::<Vec<_>>()
        });

        let mut tools = BTreeMap::new();
        let mut complete = true;
        let mut incomplete = Vec::new();
        let mut writers_quiescent = true;
        for (name, observation) in tool_results {
            writers_quiescent &= observation.writers_quiescent;
            match observation.result {
                Ok(version) => {
                    tools.insert(name, version);
                }
                Err(reason) => {
                    complete = false;
                    incomplete.push(format!("{name}: {reason}"));
                    tools.insert(name, ToolVersionFingerprint::Unavailable { reason });
                }
            }
        }

        let input = ProfileFingerprint {
            schema_version: 1,
            os: std::env::consts::OS,
            architecture: std::env::consts::ARCH,
            environment,
            tools,
        };
        Self {
            digest: complete.then(|| digest(&input)),
            writers_quiescent,
            incomplete,
        }
    }
}
