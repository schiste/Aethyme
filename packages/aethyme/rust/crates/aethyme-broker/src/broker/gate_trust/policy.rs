//! The commands a gate policy would run, and how they are digested.

use super::*;

/// One repository-defined command the policy would run.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PolicyCommand {
    /// `gate`, `prepare.step`, `prepare.offline_step` or `prepare.runtime`.
    pub source: &'static str,
    pub name: String,
    pub command: String,
}

/// The executable policy of one source tree and its digest.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GatePolicy {
    pub policy_sha256: String,
    pub commands: Vec<PolicyCommand>,
}

impl GatePolicy {
    /// Digest gates by name and `definition_hash` -- which already covers the
    /// command and every field that changes how it executes -- and preparation
    /// by each step and runtime command. Explicit shared package-cache aliases
    /// are included because they change the environment available to a step.
    pub(crate) fn from_parts(gates: &[Gate], prepare: Option<&PreparationConfig>) -> Self {
        let mut commands = Vec::new();
        let mut gate_digests = gates
            .iter()
            .map(|gate| {
                commands.push(PolicyCommand {
                    source: "gate",
                    name: gate.name.clone(),
                    command: gate.command.clone(),
                });
                serde_json::json!({ "name": gate.name, "definition_hash": gate.definition_hash })
            })
            .collect::<Vec<_>>();
        gate_digests.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        let mut prepare_digests = Vec::new();
        if let Some(config) = prepare {
            for runtime in &config.runtimes {
                commands.push(argv_command(
                    "prepare.runtime",
                    &runtime.name,
                    &runtime.command,
                ));
                prepare_digests.push(serde_json::json!({
                    "runtime": runtime.name, "command": runtime.command,
                }));
            }
            for step in &config.steps {
                commands.push(argv_command("prepare.step", &step.name, &step.command));
                if let Some(offline) = &step.offline_command {
                    commands.push(argv_command("prepare.offline_step", &step.name, offline));
                }
                let mut step_digest = serde_json::json!({
                    "step": step.name,
                    "command": step.command,
                    "offline_command": step.offline_command,
                });
                if !step.shared_package_caches.is_empty() {
                    step_digest["shared_package_caches"] =
                        serde_json::json!(&step.shared_package_caches);
                }
                prepare_digests.push(step_digest);
            }
        }
        let bytes = serde_json::to_vec(&serde_json::json!({
            "schema_version": POLICY_SCHEMA_VERSION,
            "gates": gate_digests,
            "prepare": prepare_digests,
        }))
        .expect("policy digest input is plain JSON");
        Self {
            policy_sha256: format!("{:x}", Sha256::digest(bytes)),
            commands,
        }
    }

    /// A policy that runs nothing needs no trust.
    pub fn runs_commands(&self) -> bool {
        !self.commands.is_empty()
    }
}

fn argv_command(source: &'static str, name: &str, argv: &[String]) -> PolicyCommand {
    PolicyCommand {
        source,
        name: name.to_string(),
        command: argv
            .iter()
            .map(|part| shell_word(part))
            .collect::<Vec<_>>()
            .join(" "),
    }
}
