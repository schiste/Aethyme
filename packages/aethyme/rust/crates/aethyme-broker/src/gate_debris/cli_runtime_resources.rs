//! Listing and removing resources through the command line runtime.

use super::*;

impl ContainerRuntime for CliContainerRuntime {
    fn name(&self) -> &str {
        &self.name
    }

    fn list_labelled(&self) -> Result<Vec<RuntimeResource>, String> {
        let filter = format!("label={LABEL_REPO}");
        let containers = self.run(&[
            "ps",
            "-a",
            "--no-trunc",
            "--filter",
            &filter,
            "--format",
            "{{json .}}",
        ])?;
        let volumes = self.run(&[
            "volume",
            "ls",
            "--filter",
            &filter,
            "--format",
            "{{json .}}",
        ])?;
        let mut resources = parse_runtime_lines(RuntimeResourceKind::Container, &containers)?;
        resources.extend(parse_runtime_lines(RuntimeResourceKind::Volume, &volumes)?);
        Ok(resources)
    }

    fn remove(&self, resource: &RuntimeResource) -> Result<(), String> {
        match resource.kind {
            RuntimeResourceKind::Container => self.run(&["rm", "-f", &resource.handle]),
            RuntimeResourceKind::Volume => self.run(&["volume", "rm", &resource.handle]),
        }
        .map(|_| ())
    }
}
