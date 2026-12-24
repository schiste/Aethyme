//! Hooks, port, labels and container name of a component.

use super::{DriverContext, LABEL_COMPONENT, LABEL_ENV, LABEL_REPO, project_name};
use crate::environments::exec::{DriverError, run_hook};
use serde_json::Value;

impl DriverContext<'_> {
    pub fn hook(&self, label: &str, text: &str) -> Result<Option<Value>, DriverError> {
        run_hook(
            &format!("{}: {label}", self.component.name),
            text,
            self.cwd(),
            &self.component.pass_env,
            &self.vars(),
            &self.phase_log(label),
            self.component.hook_timeout(self.hook_timeout),
        )
        .map(|outcome| outcome.receipt)
    }

    pub(super) fn port(&self) -> Option<u16> {
        self.bindings.ports.get(&self.component.name).copied()
    }

    pub(super) fn labels(&self) -> [(&'static str, String); 3] {
        [
            (LABEL_REPO, self.environment.repository.clone()),
            (LABEL_ENV, self.environment.env_id.clone()),
            (LABEL_COMPONENT, self.component.name.clone()),
        ]
    }

    pub(super) fn container_name(&self) -> String {
        format!(
            "{}-{}",
            project_name(&self.bindings.namespace),
            self.component.name
        )
    }
}
