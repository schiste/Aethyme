//! The command line container runtime.

use super::*;

/// A Docker-compatible CLI (`docker`, `podman`).
#[derive(Debug, Clone)]
pub struct CliContainerRuntime {
    pub(super) program: PathBuf,
    pub(super) name: String,
}

impl CliContainerRuntime {
    /// The runtime named by [`CONTAINER_RUNTIME_ENV`], else `docker` or
    /// `podman` from `PATH`. `Ok(None)` means there is none to ask -- not an
    /// error: most repositories' gates start no containers.
    pub fn discover() -> Option<Self> {
        let requested = std::env::var(CONTAINER_RUNTIME_ENV).ok();
        match requested.as_deref().map(str::trim) {
            Some("none") => None,
            Some(program) if !program.is_empty() => {
                let path = PathBuf::from(program);
                let resolved = if path.components().count() > 1 {
                    path.is_file().then_some(path)
                } else {
                    find_on_path(program)
                };
                resolved.map(Self::with_program)
            }
            _ => ["docker", "podman"]
                .into_iter()
                .find_map(find_on_path)
                .map(Self::with_program),
        }
    }

    fn with_program(program: PathBuf) -> Self {
        let name = program
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| program.to_string_lossy().into_owned());
        Self { program, name }
    }

    pub(super) fn run(&self, args: &[&str]) -> Result<String, String> {
        let mut command = Command::new(&self.program);
        command.args(args);
        let output = crate::bounded_output::output_within(&mut command, RUNTIME_BUDGET)
            .map_err(|error| format!("{} {}: {error}", self.name, args.join(" ")))?
            .ok_or_else(|| {
                format!(
                    "{} {} did not answer within {}s",
                    self.name,
                    args.join(" "),
                    RUNTIME_BUDGET.as_secs()
                )
            })?;
        if !output.status.success() {
            return Err(format!(
                "{} {} failed: {}",
                self.name,
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}
