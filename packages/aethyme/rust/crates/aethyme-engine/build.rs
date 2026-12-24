//! Build script captures source identity so `aethyme-engine-cli` can identify
//! the exact checkout it was built from. The library is a separate package
//! (src/Cargo.toml) because this script reruns at every commit.

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[path = "build_script/diff_index.rs"]
mod diff_index;
#[path = "build_script/file_watch.rs"]
mod file_watch;
#[path = "build_script/git_env.rs"]
mod git_env;
#[path = "build_script/git_run.rs"]
mod git_run;
#[path = "build_script/local_config.rs"]
mod local_config;
#[path = "build_script/locations.rs"]
mod locations;
#[path = "build_script/ref_watch.rs"]
mod ref_watch;
#[path = "build_script/revision.rs"]
mod revision;
#[path = "build_script/watch_paths.rs"]
mod watch_paths;
use diff_index::copied_git_index_for_diff;
use file_watch::{add_file_watch, add_tracked_files};
use git_env::{null_device, source_git_environment};
use git_run::{git_exit_code, git_output, git_stdout_bounded};
use local_config::local_git_config_state;
use locations::{canonical_git_directory, manifest_dir};
use ref_watch::add_current_ref_watch;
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
