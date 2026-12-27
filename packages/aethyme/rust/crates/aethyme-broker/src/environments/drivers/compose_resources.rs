//! Inspecting a Compose project.

use super::{ComposeDriver, DriverContext, yaml_scalar};
use crate::environments::engine::{ComposeCli, EngineCli};
use crate::environments::exec::{DriverError, io};
use crate::managed_services::FullContainerId;
use std::collections::BTreeMap;
use std::path::PathBuf;

impl ComposeDriver {
    /// Container ids carrying the project's label, under either the Docker
    /// Compose or the podman-compose label.
    pub(super) fn project_ids(
        engine: &EngineCli,
        ctx: &DriverContext<'_>,
        project: &str,
    ) -> Result<Vec<String>, DriverError> {
        let mut ids = Vec::new();
        for label in ["com.docker.compose.project", "io.podman.compose.project"] {
            let filter = format!("label={label}={project}");
            let out = engine.run(
                &[
                    "ps",
                    "-a",
                    "--no-trunc",
                    "--filter",
                    &filter,
                    "--format",
                    "{{.ID}}",
                ],
                ctx.cwd(),
                &BTreeMap::new(),
            )?;
            for line in out.lines().map(str::trim).filter(|l| !l.is_empty()) {
                let id = FullContainerId::parse(line).ok_or_else(|| {
                    DriverError::Engine(format!(
                        "{} printed a non-full container id {line:?}",
                        engine.engine.as_str()
                    ))
                })?;
                if !ids.contains(&id.as_str().to_string()) {
                    ids.push(id.as_str().to_string());
                }
            }
        }
        Ok(ids)
    }

    /// An override file adding Aethyme's labels to every service, so leaked
    /// containers stay discoverable by `broker doctor`.
    pub(super) fn labels_override(
        compose: &ComposeCli,
        ctx: &DriverContext<'_>,
        project: &str,
    ) -> Result<PathBuf, DriverError> {
        let mut args: Vec<String> = vec!["-p".into(), project.into()];
        args.extend(Self::file_args(ctx));
        args.extend(["config".into(), "--services".into()]);
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let services = compose.run(&refs, ctx.cwd(), &ctx.vars())?;
        let mut yaml = String::from("services:\n");
        for service in services.lines().map(str::trim).filter(|s| !s.is_empty()) {
            yaml.push_str(&format!("  {}:\n    labels:\n", yaml_scalar(service)));
            for (key, value) in ctx.labels() {
                yaml.push_str(&format!(
                    "      {}: {}\n",
                    yaml_scalar(key),
                    yaml_scalar(&value)
                ));
            }
        }
        let path = ctx
            .directory
            .join(format!("{}.compose-labels.yml", ctx.component.name));
        std::fs::create_dir_all(&ctx.directory).map_err(io("create environment directory"))?;
        std::fs::write(&path, yaml).map_err(io("write compose label override"))?;
        Ok(path)
    }
}
