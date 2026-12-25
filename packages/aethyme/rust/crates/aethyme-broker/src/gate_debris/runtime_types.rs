//! Container runtime resources and the runtime seam.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeResourceKind {
    Container,
    Volume,
}

/// One resource the container runtime reports, with its labels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeResource {
    pub kind: RuntimeResourceKind,
    /// The handle the runtime removes it by: a container id or a volume name.
    pub handle: String,
    pub name: String,
    pub labels: BTreeMap<String, String>,
}

/// The container runtime as the doctor uses it. A trait so tests (and CI
/// without Docker) never touch a real daemon.
pub trait ContainerRuntime {
    fn name(&self) -> &str;
    /// Every container and volume carrying an `aethyme.repo` label.
    fn list_labelled(&self) -> Result<Vec<RuntimeResource>, String>;
    fn remove(&self, resource: &RuntimeResource) -> Result<(), String>;
}
