//! Environments: declared, multi-component runnable stacks per worktree
//! (#1208). This module holds the profile layer (#1209): the
//! `.aethyme/environments.toml` schema, static validation, and compilation of
//! a profile into a pinned snapshot plus the host-resource requests that
//! reserve it.
//!
//! It also holds the durable layer every lifecycle step builds on (#1222):
//! the environment store (`environments.db`), process identities, component
//! logs and the host supervisor, and the runtime drivers that provision,
//! start, stop and destroy components (#1210).
//!
//! Aethyme supplies lifecycle, admission and routing; the repository supplies
//! commands. Nothing here knows any stack: a profile is components with
//! commands, and those commands are opaque strings run with `sh -c`.

pub use compile::{
    CompileContext, CompiledComponent, CompiledEnvironment, EnvironmentOwner, compile,
    environment_id,
};
pub use spec::{EnvironmentsFile, HostEnvironmentsFile};
use std::path::PathBuf;
pub use validate::{Diagnostic, validate};

mod declaration_files;
mod declaration_parse;

pub use declaration_files::{host_file_beside, load_host_file, load_repository_file};
pub use declaration_parse::parse_loaded;

pub mod activity;

mod approval;

pub mod budget_outcomes;

pub mod budgets;

pub mod cache;

pub mod cli;

pub mod compile;

pub mod drivers;

pub mod engine;

pub mod exec;

pub mod identity;

pub mod infer;

mod inspect;

pub mod lifecycle;

pub mod logs;

pub mod metrics;

mod operate;

mod park;

pub mod prebuild;

mod preempt;

pub mod proxy;

pub mod routes;

pub mod shared;

pub mod spec;

pub mod store;

pub mod supervisor;

pub mod supervisor_log;

pub mod validate;

#[cfg(test)]
mod activity_tests;

#[cfg(test)]
mod approval_tests;

#[cfg(test)]
mod budget_outcomes_tests;

#[cfg(test)]
mod budgets_tests;

#[cfg(test)]
mod cache_tests;

/// `python3 -m http.server` for the tests' components, without the reverse DNS
/// lookup it makes between bind and listen (`socket.getfqdn`). On the
/// `macos-26-intel` runners these components never listened within their 20 s
/// health timeout. Append the port.
#[cfg(test)]
macro_rules! test_http_server {
    () => {
        "exec python3 -c \"import socket,runpy,sys;socket.getfqdn=str;\
         runpy.run_module(sys.argv.pop(1),run_name=sys.argv.pop(1))\" \
         http.server __main__ --bind 127.0.0.1"
    };
}
#[cfg(test)]
mod drivers_tests;

#[cfg(test)]
mod infer_tests;

#[cfg(test)]
mod lifecycle_tests;

#[cfg(test)]
mod metrics_tests;

#[cfg(test)]
mod park_tests;

#[cfg(test)]
mod prebuild_tests;

#[cfg(test)]
mod preempt_tests;

#[cfg(test)]
mod proxy_tests;

#[cfg(test)]
mod shared_tests;

#[cfg(test)]
mod store_tests;

#[cfg(test)]
mod tests;

/// Repository-relative location of the environments file.
pub const ENVIRONMENTS_FILE: &str = ".aethyme/environments.toml";

/// Host-scoped settings (host pool limits), under the host state directory.
pub const HOST_ENVIRONMENTS_FILE: &str = "environments.toml";

/// A file read from disk, with the bytes' digest and a parse result whose
/// error, if any, is already a located diagnostic.
pub struct Loaded<T> {
    pub path: PathBuf,
    pub digest: String,
    pub value: Result<T, Box<Diagnostic>>,
}

/// Every generic environment probe uses the same Git binary and failure
/// diagnostics. Keep stdout intact for NUL-delimited path records.
fn git_output(dir: &std::path::Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = crate::git::git_command()
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|error| format!("git {}: {error}", args.join(" ")))?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

fn git_trimmed(dir: &std::path::Path, args: &[&str]) -> Result<String, String> {
    let stdout = git_output(dir, args)?;
    Ok(String::from_utf8_lossy(&stdout).trim().to_string())
}

#[test]
fn git_output_keeps_whitespace_and_nul_record_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let setting = "aethyme.example=  spaced name  ";
    let key = "aethyme.example";
    let paths = ["-c", setting, "config", "--null", "--get", key];
    let text = ["-c", setting, "config", "--get", key];
    assert_eq!(
        git_output(dir.path(), &paths).unwrap(),
        b"  spaced name  \0"
    );
    assert_eq!(git_trimmed(dir.path(), &text).unwrap(), "spaced name");
}
