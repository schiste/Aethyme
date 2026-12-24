//! Running commands through Compose.

use super::{ComposeCli, ENGINE_BUDGET, EngineCli, find_on_path, run_program};
use crate::environments::exec::DriverError;
use crate::environments::spec::Engine;
use std::collections::BTreeMap;
use std::path::Path;

impl EngineCli {
    pub fn compose(&self) -> Result<ComposeCli, DriverError> {
        if !self.engine.supports_compose() {
            return Err(DriverError::Unsupported(format!(
                "the {} engine has no compose support",
                self.engine.as_str()
            )));
        }
        let plugin = ComposeCli {
            program: self.program.clone(),
            prefix: vec!["compose".into()],
        };
        if plugin
            .run(&["version"], Path::new("/"), &BTreeMap::new())
            .is_ok()
        {
            return Ok(plugin);
        }
        let standalone = match self.engine {
            Engine::Podman => "podman-compose",
            _ => "docker-compose",
        };
        find_on_path(standalone)
            .map(|program| ComposeCli {
                program,
                prefix: Vec::new(),
            })
            .ok_or_else(|| {
                DriverError::Engine(format!(
                    "neither `{} compose` nor `{standalone}` is available",
                    self.engine.as_str()
                ))
            })
    }
}

impl ComposeCli {
    pub fn run(
        &self,
        args: &[&str],
        cwd: &Path,
        vars: &BTreeMap<String, String>,
    ) -> Result<String, DriverError> {
        let mut full: Vec<&str> = self.prefix.iter().map(String::as_str).collect();
        full.extend_from_slice(args);
        let name = self
            .program
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        run_program(&self.program, &name, &full, cwd, vars, ENGINE_BUDGET)
    }
}
