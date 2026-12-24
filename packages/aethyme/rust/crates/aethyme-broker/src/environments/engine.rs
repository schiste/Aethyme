//! Container engine selection for `compose` and `container` components
//! (#1210).
//!
//! Order: the component's `engine` (or `[engine] default`, already folded
//! into the snapshot), then `AETHYME_CONTAINER_RUNTIME` -- the variable
//! `broker doctor` already honours -- then `docker` or `podman` on `PATH`.
//! Switching engines never requires a profile edit.

use super::spec::Engine;
use std::path::PathBuf;
use std::time::Duration;

mod command;
mod compose;
mod containers;
mod discovery;

use command::run_program;
use discovery::find_on_path;
pub use discovery::resolve;

/// One engine call. A wedged daemon must not hang a lifecycle step.
pub const ENGINE_BUDGET: Duration = Duration::from_secs(120);

const ENGINE_OUTPUT_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineCli {
    pub engine: Engine,
    pub program: PathBuf,
}

/// How compose is invoked: the engine's plugin (`docker compose`) when it
/// answers, else the standalone binary (`docker-compose`, `podman-compose`).
/// Hosts with only the standalone binary are common (Homebrew installs it
/// without the CLI plugin), and both accept the same subcommands used here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposeCli {
    pub program: PathBuf,
    /// `["compose"]` for the plugin form, empty for a standalone binary.
    pub prefix: Vec<String>,
}
