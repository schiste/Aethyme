//! Launcher chain -> direct argv, offline.
//!
//! `pnpm exec X`, `npm exec X` and `npx [-y] X[@version]` each keep a Node
//! process alive in front of the server. When the package is already
//! installed the launcher adds nothing: this module finds the installed
//! executable and returns an argv that starts it directly.
//!
//! The guarantees:
//! - Nothing is run. The package manager is never executed; files are only
//!   stat'ed and read (`package.json`, a script's first line, a shim).
//! - Nothing is downloaded. Only `node_modules` between the working directory
//!   and its project root (the nearest repository root or directory holding
//!   a lockfile or workspace file), and, for a pinned version or an entry
//!   with `allow_cached`, npm's own `_npx` cache are searched. When nothing
//!   matches, the result says so and keeps the declared argv.
//! - Launchers it does not resolve (`yarn`, `bunx`, `bun x`, `pnpx`,
//!   `pnpm dlx`, `env NAME=VALUE ...`) are reported unresolved, never
//!   executed. Anything else is treated as the program it names.
//! - A script's `#!/usr/bin/env <program>` line is resolved against the
//!   caller's `PATH` now, and a pnpm-style `#!/bin/sh` shim is read to its
//!   target and started as `<node> <target>`, so the server does not need
//!   `PATH` to start.

use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

mod changes;
mod direct;
mod entry;
mod executables;
mod identity;
mod launchers;
mod manifest;
mod package;
mod package_bin;
mod project;
mod shim;
mod spec;
mod types;
mod version;

pub use changes::identity_changes;
use direct::{Found, find_bin, resolve_bin, resolve_direct};
pub use entry::resolve;
pub use executables::{is_executable_file, is_shell, read_shebang, search_path};
use identity::finalize;
use launchers::parse_launcher;
use manifest::{Manifest, read_manifest};
use package::resolve_package;
use package_bin::found_package;
pub use project::{npm_cache_dir, project_directories};
pub use shim::{ShimTarget, parse_node_shim};
pub(crate) use spec::parse_spec;
pub(crate) use types::PackageSpec;
use types::{failure, program_name};
use version::{VersionWant, version_want};

/// A file's identity as far as change detection needs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileIdentity {
    /// Canonical path (symlinks resolved).
    pub path: PathBuf,
    pub size: u64,
    pub mtime_s: i64,
    pub mtime_nsec: i64,
}

/// The executable that will run, and for scripts the interpreter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutableIdentity {
    pub file: FileIdentity,
    /// The `#!` line without `#!`, for scripts.
    pub shebang: Option<String>,
    pub interpreter: Option<FileIdentity>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    /// The declared argv starts with the program itself.
    Direct,
    /// `node_modules/.bin/<bin>` in the working directory or an ancestor.
    NodeModulesBin,
    /// `node_modules/<package>` in the working directory or an ancestor.
    InstalledPackage,
    /// npm's `_npx` cache.
    NpxCache,
    Unresolved,
}

/// The installed package a launcher form resolved to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PackageInfo {
    pub name: String,
    pub requested: Option<String>,
    pub version: Option<String>,
    pub directory: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
pub struct Resolution {
    pub declared: Vec<String>,
    /// The direct argv, or the declared argv when unresolved.
    pub argv: Vec<String>,
    pub launcher: Option<&'static str>,
    pub method: Method,
    pub resolved: bool,
    /// Why resolution failed (a stable code), when it did.
    pub reason: Option<&'static str>,
    pub message: Option<String>,
    pub package: Option<PackageInfo>,
    pub notes: Vec<String>,
    pub identity: Option<ExecutableIdentity>,
    /// `NODE_PATH` a parsed pnpm shim would have exported; applied the way
    /// the shim does (prepended to the caller's value).
    pub node_path: Option<String>,
}

/// What resolution reads from the caller.
pub struct ResolveInput<'a> {
    pub argv: &'a [String],
    /// The server's working directory: where `node_modules` is looked for.
    pub cwd: &'a Path,
    /// The caller's `PATH`, for bare program names and `#!/usr/bin/env`.
    pub path_env: Option<&'a OsStr>,
    /// npm's cache directory (`$npm_config_cache`, else `~/.npm`).
    pub npm_cache: Option<&'a Path>,
    /// Whether an unpinned request may use a copy from npm's cache.
    pub allow_cached: bool,
}

struct Failure {
    reason: &'static str,
    message: String,
}

/// Files that mark a project root for the `node_modules` walk.
pub const PROJECT_MARKERS: &[&str] = &[
    "pnpm-workspace.yaml",
    "pnpm-lock.yaml",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
];

enum Launch {
    Direct,
    Bin {
        launcher: &'static str,
        bin: String,
        rest: Vec<String>,
    },
    Package {
        launcher: &'static str,
        spec: PackageSpec,
        rest: Vec<String>,
    },
}

/// The argv that runs a resolved file, its identity and notes.
#[derive(Debug, Clone)]
pub struct Finalized {
    pub argv: Vec<String>,
    pub identity: ExecutableIdentity,
    pub notes: Vec<String>,
    pub node_path: Option<String>,
}
