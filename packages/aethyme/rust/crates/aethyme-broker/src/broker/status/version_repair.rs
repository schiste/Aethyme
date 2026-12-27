//! Repairing a stale local CLI.

use super::*;

impl Broker {
    pub(in super::super) fn repair_local_cli_version(
        &mut self,
        version: &VersionDriftReport,
    ) -> VersionRepairReport {
        let placeholder_commands = local_cli_repair_commands(None, None);
        let placeholder_command = placeholder_commands[0].clone();
        match version.status {
            VersionDriftStatus::Current | VersionDriftStatus::AheadOfIntegration => {
                return VersionRepairReport {
                    status: DoctorRepairStatus::NotNeeded,
                    attempted: false,
                    command: placeholder_command.clone(),
                    install_source: None,
                    integration_head: version.integration_head.clone(),
                    exit_code: None,
                    duration_ms: 0,
                    message: format!(
                        "no local CLI repair needed for version status {}",
                        version.status.as_str()
                    ),
                    stdout_tail: Vec::new(),
                    stderr_tail: Vec::new(),
                    commands: placeholder_commands.clone(),
                    steps: Vec::new(),
                };
            }
            VersionDriftStatus::NotAethymeSource | VersionDriftStatus::Unknown => {
                return VersionRepairReport {
                    status: DoctorRepairStatus::Skipped,
                    attempted: false,
                    command: placeholder_command.clone(),
                    install_source: None,
                    integration_head: version.integration_head.clone(),
                    exit_code: None,
                    duration_ms: 0,
                    message: format!(
                        "local CLI repair is available only for comparable Aethyme source checkouts; version status is {}",
                        version.status.as_str()
                    ),
                    stdout_tail: Vec::new(),
                    stderr_tail: Vec::new(),
                    commands: placeholder_commands.clone(),
                    steps: Vec::new(),
                };
            }
            VersionDriftStatus::BehindIntegration
            | VersionDriftStatus::ReleaseBehindIntegration => {}
        }

        let Some(integration_head) = version.integration_head.as_deref() else {
            return VersionRepairReport {
                status: DoctorRepairStatus::Skipped,
                attempted: false,
                command: placeholder_command.clone(),
                install_source: None,
                integration_head: None,
                exit_code: None,
                duration_ms: 0,
                message: "integration head is unavailable; cannot choose a repair source".into(),
                stdout_tail: Vec::new(),
                stderr_tail: Vec::new(),
                commands: placeholder_commands.clone(),
                steps: Vec::new(),
            };
        };
        if !version.repo_is_aethyme_source {
            return VersionRepairReport {
                status: DoctorRepairStatus::Skipped,
                attempted: false,
                command: placeholder_command,
                install_source: None,
                integration_head: Some(integration_head.to_string()),
                exit_code: None,
                duration_ms: 0,
                message: "not an Aethyme source checkout; refusing to reinstall local CLI".into(),
                stdout_tail: Vec::new(),
                stderr_tail: Vec::new(),
                commands: placeholder_commands,
                steps: Vec::new(),
            };
        }

        let temp_root = self
            .main_root
            .join(".aethyme/run/version-repair")
            .join(format!(
                "install-{}-{}-{}",
                short_commit(integration_head),
                std::process::id(),
                now_ms()
            ));
        let install_bin = cargo_install_bin_dir();
        let commands = local_cli_repair_commands(Some(&temp_root), Some(&install_bin));
        let command = commands[0].clone();
        let start = now_ms();
        let worktree = self
            .repo
            .worktree_add_detached(&temp_root, integration_head);
        if let Err(err) = worktree {
            return VersionRepairReport {
                status: DoctorRepairStatus::Fail,
                attempted: true,
                command,
                install_source: Some(temp_root.to_string_lossy().into_owned()),
                integration_head: Some(integration_head.to_string()),
                exit_code: None,
                duration_ms: now_ms().saturating_sub(start),
                message: format!("failed to create temporary integration worktree: {err}"),
                stdout_tail: Vec::new(),
                stderr_tail: Vec::new(),
                commands,
                steps: Vec::new(),
            };
        }

        let specs = local_cli_repair_step_specs(Some(&temp_root), Some(&install_bin));
        let steps = execute_version_repair_steps(&specs, |command| {
            let output = Command::new(&command[0])
                .args(&command[1..])
                .current_dir(&temp_root)
                .output()
                .map_err(|error| error.to_string())?;
            let mut success = output.status.success();
            let mut stderr = String::from_utf8_lossy(&output.stderr).into_owned();
            let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
            if success && !active_version_matches(command, &stdout, integration_head) {
                success = false;
                stderr.push_str(&format!(
                    "\nactive PATH binary does not identify integration commit {}; PATH precedence still needs repair",
                    short_commit(integration_head)
                ));
            }
            Ok(RepairCommandOutput {
                success,
                exit_code: output.status.code(),
                stdout,
                stderr,
            })
        });
        let duration_ms = now_ms().saturating_sub(start);
        let _ = self.repo.worktree_remove(&temp_root, true);
        let all_passed = steps.iter().all(|step| step.success);
        let failed = steps
            .iter()
            .filter(|step| !step.success)
            .map(|step| format!("{} {}", step.component, step.action))
            .collect::<Vec<_>>();
        let stdout_tail = combined_repair_tail(&steps, true);
        let stderr_tail = combined_repair_tail(&steps, false);
        let exit_code = steps
            .iter()
            .find(|step| !step.success)
            .or_else(|| steps.last())
            .and_then(|step| step.exit_code);
        VersionRepairReport {
            status: if all_passed {
                DoctorRepairStatus::Pass
            } else {
                DoctorRepairStatus::Fail
            },
            attempted: true,
            command,
            install_source: Some(temp_root.to_string_lossy().into_owned()),
            integration_head: Some(integration_head.to_string()),
            exit_code,
            duration_ms,
            message: if all_passed {
                format!(
                    "installed and verified aethyme plus aethyme-engine-cli from {} {}; rerun doctor to observe the repaired binaries",
                    version.integration_branch,
                    short_commit(integration_head)
                )
            } else {
                format!(
                    "local binary repair from {} {} failed at: {}",
                    version.integration_branch,
                    short_commit(integration_head),
                    failed.join(", ")
                )
            },
            stdout_tail,
            stderr_tail,
            commands,
            steps,
        }
    }
}
