//! Old toolchains: exact-version Rust toolchains (`~/.rustup/toolchains`) and
//! Volta Node images (`~/.volta/tools/image/node`) nothing names or runs.
//!
//! Both are downloads their managers can fetch again, so a wrong removal costs
//! a download, not data; what is not a download is kept. A version goes only
//! when every one of these was read and cleared it: the managers' own
//! defaults, the pins and scripts of every repository recorded on this host,
//! and the files running processes have open. Evidence that cannot be read
//! keeps everything.

use super::rules::{self, Candidate, Discovery, Removal, RuleId};
use super::scratch::Cwds;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

mod discovery;
mod keep_checks;
mod pinned_versions;

pub use discovery::discover;
use keep_checks::kept_by_itself;
pub use keep_checks::needed;
pub use pinned_versions::names;
pub use pinned_versions::pins;

/// What could need a toolchain, each part as read or why it was not.
pub struct Evidence {
    /// Every text that names versions, joined.
    pub pins: Result<String, String>,
    /// Executables, libraries and working directories of running processes.
    pub open: Cwds,
}

/// Lines that name a toolchain, by the files they are read from.
const PIN_SEARCHES: &[(&str, &[&str])] = &[
    (
        "[0-9]+\\.[0-9]+|nightly-",
        &[
            "*rust-toolchain",
            "*rust-toolchain.toml",
            "*.nvmrc",
            "*.node-version",
            "*.tool-versions",
            "*mise.toml",
        ],
    ),
    ("\"node\"[[:space:]]*:", &["*package.json"]),
    (
        // Every version in a script, not only the line that runs the tool:
        // `RUST=1.96.0` may be read by `cargo +$RUST` further down.
        "[0-9]+\\.[0-9]+\\.[0-9]+|nightly-[0-9]",
        &["*.sh", "*.yml", "*.yaml", "*Makefile", "*.mk", "*justfile"],
    ),
];
