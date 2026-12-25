//! Running the repair steps.

use super::*;

pub(in super::super) fn local_cli_repair_commands(
    source_root: Option<&Path>,
    install_bin: Option<&Path>,
) -> Vec<Vec<String>> {
    local_cli_repair_step_specs(source_root, install_bin)
        .into_iter()
        .map(|step| step.command)
        .collect()
}

pub(in super::super) fn execute_version_repair_steps(
    specs: &[RepairStepSpec],
    mut run: impl FnMut(&[String]) -> Result<RepairCommandOutput, String>,
) -> Vec<VersionRepairStep> {
    specs
        .iter()
        .map(|spec| match run(&spec.command) {
            Ok(output) => VersionRepairStep {
                component: spec.component.into(),
                action: spec.action.into(),
                command: spec.command.clone(),
                success: output.success,
                exit_code: output.exit_code,
                stdout_tail: tail_lines(&output.stdout, 12),
                stderr_tail: tail_lines(&output.stderr, 12),
            },
            Err(error) => VersionRepairStep {
                component: spec.component.into(),
                action: spec.action.into(),
                command: spec.command.clone(),
                success: false,
                exit_code: None,
                stdout_tail: Vec::new(),
                stderr_tail: vec![error],
            },
        })
        .collect()
}

pub(in super::super) fn combined_repair_tail(
    steps: &[VersionRepairStep],
    stdout: bool,
) -> Vec<String> {
    let mut lines = steps
        .iter()
        .flat_map(|step| {
            let source = if stdout {
                &step.stdout_tail
            } else {
                &step.stderr_tail
            };
            source
                .iter()
                .map(|line| format!("{} {}: {line}", step.component, step.action))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    if lines.len() > 12 {
        lines = lines.split_off(lines.len() - 12);
    }
    lines
}

pub(crate) fn shell_quote(value: &str) -> String {
    if !value.is_empty()
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'_' | b'-' | b':' | b'@')
        })
    {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}
