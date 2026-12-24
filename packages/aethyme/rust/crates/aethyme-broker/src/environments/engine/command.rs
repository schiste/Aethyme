//! Running engine commands within a budget.

use super::{ENGINE_BUDGET, ENGINE_OUTPUT_LIMIT, EngineCli};
use crate::environments::exec::DriverError;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

impl EngineCli {
    /// Run the engine with a cleared environment plus `vars`, under the
    /// engine budget. Returns stdout; a non-zero exit is an error with stderr.
    pub fn run(
        &self,
        args: &[&str],
        cwd: &Path,
        vars: &BTreeMap<String, String>,
    ) -> Result<String, DriverError> {
        run_program(
            &self.program,
            self.engine.as_str(),
            args,
            cwd,
            vars,
            ENGINE_BUDGET,
        )
    }

    /// [`Self::run`] with a shorter budget, for best-effort queries.
    pub fn run_within(
        &self,
        args: &[&str],
        cwd: &Path,
        budget: Duration,
    ) -> Result<String, DriverError> {
        run_program(
            &self.program,
            self.engine.as_str(),
            args,
            cwd,
            &BTreeMap::new(),
            budget,
        )
    }
}

pub(super) fn run_program(
    program: &Path,
    name: &str,
    args: &[&str],
    cwd: &Path,
    vars: &BTreeMap<String, String>,
    budget: Duration,
) -> Result<String, DriverError> {
    let mut command = Command::new(program);
    command.args(args).current_dir(cwd).env_clear();
    for variable in super::super::exec::INHERITED_VARIABLES
        .iter()
        .copied()
        .chain([
            "DOCKER_HOST",
            "DOCKER_CONTEXT",
            "DOCKER_CONFIG",
            "CONTAINER_HOST",
            "XDG_RUNTIME_DIR",
        ])
    {
        if let Some(value) = std::env::var_os(variable) {
            command.env(variable, value);
        }
    }
    command.envs(vars);
    let label = format!("{name} {}", args.join(" "));
    let outcome = crate::bounded_output::output_limited_in_owned_group(
        &mut command,
        budget,
        ENGINE_OUTPUT_LIMIT,
    )
    .map_err(|error| DriverError::Engine(format!("{label}: {error}")))?;
    match outcome {
        crate::bounded_output::LimitedOutput::Completed(output) if output.status.success() => {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        }
        crate::bounded_output::LimitedOutput::Completed(output) => {
            Err(DriverError::Engine(format!(
                "{label} failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )))
        }
        crate::bounded_output::LimitedOutput::Deadline => Err(DriverError::Engine(format!(
            "{label} did not answer within {}s",
            budget.as_secs()
        ))),
        crate::bounded_output::LimitedOutput::OutputLimit => Err(DriverError::Engine(format!(
            "{label}: output limit exceeded"
        ))),
    }
}
