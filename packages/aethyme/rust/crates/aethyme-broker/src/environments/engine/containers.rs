//! Container availability and removal arguments.

use super::EngineCli;
use crate::environments::spec::Engine;
use std::collections::BTreeMap;
use std::path::Path;

impl EngineCli {
    /// Whether the engine answers at all (used to skip conformance tests).
    pub fn available(&self) -> bool {
        let args: &[&str] = match self.engine {
            Engine::Container => &["system", "status"],
            _ => &["info"],
        };
        self.run(args, Path::new("/"), &BTreeMap::new()).is_ok()
    }

    /// The verb that force-removes a container.
    pub fn remove_args<'a>(&self, id: &'a str) -> Vec<&'a str> {
        match self.engine {
            Engine::Container => vec!["delete", "--force", id],
            _ => vec!["rm", "-f", id],
        }
    }
}
