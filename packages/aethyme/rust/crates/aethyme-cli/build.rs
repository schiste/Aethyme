//! Build script captures source identity and build time for `aethyme --version`.
//! Best-effort by design — building without Git or `date` still succeeds with
//! empty source identity and an `unknown` build date.

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[path = "build_script/git_config.rs"]
mod git_config;
#[path = "build_script/git_environment.rs"]
mod git_environment;
#[path = "build_script/git_queries.rs"]
mod git_queries;
#[path = "build_script/index_copy.rs"]
mod index_copy;
#[path = "build_script/ref_watches.rs"]
mod ref_watches;
#[path = "build_script/revision.rs"]
mod revision;
#[path = "build_script/watch_paths.rs"]
mod watch_paths;
use git_config::{canonical_git_directory, local_git_config_state};
use git_environment::{null_device, source_git_environment};
use git_queries::{git_exit_code, git_output, git_stdout_bounded};
use index_copy::copied_git_index_for_diff;
use ref_watches::{add_current_ref_watch, add_file_watch};
use revision::source_revision;
use watch_paths::emit_source_identity_reruns;

const ALWAYS_RECHECK: &str = ".aethyme-source-identity-always-recheck";
const SOURCE_ROOT_ENV: &str = "AETHYME_BUILD_SOURCE_ROOT";
const MAX_TRACKED_LIST_BYTES: usize = 4 * 1024 * 1024;
const MAX_TRACKED_PATHS: usize = 32_768;
const MAX_WATCH_DIRECTIVE_BYTES: usize = 8 * 1024 * 1024;
const MAX_GIT_ADMIN_ENTRIES: usize = 4_096;
const MAX_GIT_INDEX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_CONFIG_LIST_BYTES: usize = 1024 * 1024;

fn manifest_dir() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR")?);
    let absolute = if path.is_absolute() {
        path
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    fs::canonicalize(absolute).ok()
}

struct TemporaryGitIndex {
    path: PathBuf,
}

fn build_date() -> String {
    let output = Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output();
    match output {
        Ok(output) if output.status.success() => String::from_utf8(output.stdout)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "unknown".to_owned()),
        _ => "unknown".to_owned(),
    }
}

fn main() {
    let manifest_dir = manifest_dir();
    let (commit, revision, identity_uncertain) = source_revision(manifest_dir.as_deref());
    println!("cargo:rustc-env=AETHYME_BUILD_DATE={}", build_date());
    // Keep the old variable as a compatibility alias. It no longer claims
    // git-describe tag/ancestry semantics; consumers should use REVISION.
    println!("cargo:rustc-env=AETHYME_GIT_REVISION={revision}");
    println!("cargo:rustc-env=AETHYME_GIT_DESCRIBE={revision}");
    println!("cargo:rustc-env=AETHYME_GIT_COMMIT={commit}");
    emit_source_identity_reruns(manifest_dir.as_deref(), &commit, identity_uncertain);
}
