//! One `aethyme mcp` command in a child process: this test binary run again
//! on [`mcp_child`], with its own `HOME` and host state directory, so no case
//! reads or writes a real configuration and `exec` replaces only the child.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use aethyme_engine::build_identity::BuildIdentity;
use sha2::{Digest, Sha256};

const ARGS_ENV: &str = "AETHYME_TEST_MCP_CHILD_ARGS";
const CHILD: &str = "mcp::safety_tests::child_tests::mcp_child";
/// Everything before this line on the child's stdout is the test harness's.
const START: &str = "@@mcp-child@@\n";
/// The build identity of a child. A test binary that installs none gets one
/// per process, and the hub's socket name is derived from it.
const BUILD: &str = "mcp-child-test";

/// The hub socket a child looks for in `directory`.
pub(super) fn hub_socket(directory: &Path) -> PathBuf {
    let identity = BuildIdentity {
        revision: BUILD.to_string(),
        commit: BUILD.to_string(),
    };
    let tag = format!("{:x}", Sha256::digest(identity.to_string().as_bytes()));
    directory.join(format!("h-{}.sock", &tag[..12]))
}

/// Not a test of its own: it does nothing unless [`Host`] started it.
#[test]
fn mcp_child() {
    let Some(args) = std::env::var_os(ARGS_ENV) else {
        return;
    };
    let args: Vec<String> = serde_json::from_str(args.to_str().unwrap()).unwrap();
    print!("\n{START}");
    std::io::stdout().flush().unwrap();
    aethyme_engine::build_identity::install(BUILD, BUILD);
    let code = crate::mcp::cli::run(&args);
    std::io::stdout().flush().unwrap();
    std::process::exit(i32::from(code));
}

/// A host of its own.
pub(super) struct Host {
    _dir: tempfile::TempDir,
    pub(super) root: PathBuf,
    pub(super) state: PathBuf,
    pub(super) home: PathBuf,
    pub(super) work: PathBuf,
}

pub(super) struct Run {
    pub(super) code: Option<i32>,
    pub(super) stdout: String,
    pub(super) stderr: String,
}

impl Run {
    pub(super) fn from(output: Output) -> Self {
        let all = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let stdout = all
            .split_once(START)
            .unwrap_or_else(|| panic!("the child did not start: {all}\n{stderr}"))
            .1
            .to_string();
        Self {
            code: output.status.code(),
            stdout,
            stderr,
        }
    }

    pub(super) fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.stdout)
            .unwrap_or_else(|error| panic!("{error}: {}\n{}", self.stdout, self.stderr))
    }
}

impl Host {
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let host = Self {
            // Short: the hub's socket path lives under it (macOS limits it).
            state: root.join("s"),
            home: root.join("home"),
            work: root.join("work"),
            root,
            _dir: dir,
        };
        for path in [&host.state, &host.home, &host.work, &host.root.join("tmp")] {
            std::fs::create_dir_all(path).unwrap();
        }
        host
    }

    pub(super) fn services(&self, body: &str) {
        write(
            &self.state.join("mcp/services.toml"),
            &format!("schema = 1\n{body}"),
        );
    }

    /// `aethyme mcp <args>` in [`Self::work`].
    pub(super) fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", CHILD, "--nocapture"])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &self.home)
            .env("TMPDIR", self.root.join("tmp"))
            .env("AETHYME_HOST_STATE_DIR", &self.state)
            .env(ARGS_ENV, serde_json::to_string(args).unwrap())
            .current_dir(&self.work)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // A coverage run collects the child's lines too.
        if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
            command.env("LLVM_PROFILE_FILE", profile);
        }
        command
    }

    pub(super) fn run(&self, args: &[&str]) -> Run {
        Run::from(self.command(args).output().unwrap())
    }

    pub(super) fn events(&self) -> String {
        std::fs::read_to_string(self.state.join("mcp/events.jsonl")).unwrap_or_default()
    }
}

pub(super) fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

pub(super) fn write_executable(path: &Path, text: &str) {
    write(path, text);
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

pub(super) fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
