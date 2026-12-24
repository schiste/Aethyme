//! Names of engines and runtimes, and routing.

use super::{ComponentSpec, Engine, Runtime};

impl Engine {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::Podman => "podman",
            Self::Container => "container",
            Self::Nerdctl => "nerdctl",
        }
    }

    pub fn supports_compose(self) -> bool {
        !matches!(self, Self::Container)
    }
}

impl Runtime {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Process => "process",
            Self::Compose => "compose",
            Self::Container => "container",
            Self::Static => "static",
            Self::Hooks => "hooks",
        }
    }
}

impl ComponentSpec {
    pub fn routed(&self) -> bool {
        self.route.unwrap_or(self.runtime == Runtime::Static)
    }
}
