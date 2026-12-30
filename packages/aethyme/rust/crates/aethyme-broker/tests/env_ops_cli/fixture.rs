//! A repository with an environments file, its own host state and home, and a
//! fake `docker` first on `PATH`. No supervisor starts unless a test asks.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;

pub(crate) const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");

/// A container of another compose project, and one without any project.
pub(crate) const FOREIGN: [&str; 2] = [
    "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
    "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
];

/// `box` is the inferred minimum; a change under `db/` raises it to `big`.
pub(crate) const STACK: &str = r#"
schema = 1
default_profile = "box"
[engine]
default = "docker"
[pools.envs]
limit = 8

[[profiles]]
name = "none"
units = 0

[[profiles]]
name = "box"
units = 1
[[profiles.components]]
name = "box"
runtime = "container"
image = "alpine:3.20"
pass_env = ["FIXTURE_SECRET"]
destroy = "echo destroy-box >> '@RAN@'"

[[profiles]]
name = "big"
units = 2
[[profiles.components]]
name = "box"
runtime = "container"
image = "alpine:3.20"
destroy = "echo destroy-box >> '@RAN@'"
[[profiles.components]]
name = "stack"
runtime = "compose"
file = "compose.yml"
services = ["db"]
depends_on = ["box"]
destroy = "echo destroy-stack >> '@RAN@'"

[[rules]]
name = "schema"
paths = ["db/**"]
min_profile = "big"
"#;

pub(crate) struct Fixture {
    temp: tempfile::TempDir,
    pub(crate) repo: PathBuf,
    pub(crate) state: PathBuf,
    pub(crate) fake: PathBuf,
}

impl Fixture {
    pub(crate) fn new(environments: &str) -> Self {
        let fixture = Self::bare(environments);
        fixture.block_supervisor();
        fixture
    }

    /// As [`Self::new`], leaving `env up` free to start a real supervisor.
    pub(crate) fn bare(environments: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (repo, state, fake) = (root.join("repo"), root.join("state"), root.join("fake"));
        for directory in [&repo, &state, &fake.join("c"), &root.join("home")] {
            std::fs::create_dir_all(directory).unwrap();
        }
        let script = fake.join("docker");
        std::fs::write(&script, include_str!("fake-docker.sh")).unwrap();
        make_executable(&script);
        let fixture = Self {
            temp,
            repo,
            state,
            fake,
        };
        for (id, owner) in FOREIGN.iter().zip(["someone-else", ""]) {
            std::fs::write(fixture.fake.join("c").join(id), owner).unwrap();
        }
        fixture.git(&["init", "-q", "-b", "main"]);
        fixture.write("compose.yml", "services:\n  db:\n    image: alpine\n");
        fixture.commit(".aethyme/environments.toml", environments);
        fixture
    }

    /// A directory where the supervisor's log belongs: starting one fails, so
    /// nothing runs in the background and `env up` says so.
    fn block_supervisor(&self) {
        std::fs::create_dir_all(self.state.join("environments/supervisor.log")).unwrap();
    }

    pub(crate) fn root(&self) -> PathBuf {
        self.temp.path().canonicalize().unwrap()
    }

    /// Write `text`; `@RAN@` is the file every hook appends to.
    pub(crate) fn write(&self, path: &str, text: &str) {
        let path = self.repo.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let ran = self.root().join("ran");
        std::fs::write(&path, text.replace("@RAN@", &ran.to_string_lossy())).unwrap();
    }

    pub(crate) fn commit(&self, path: &str, text: &str) {
        self.write(path, text);
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", "change"]);
    }

    pub(crate) fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(&self.repo)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    /// A second checkout of the same repository.
    pub(crate) fn worktree(&self, name: &str) -> PathBuf {
        let path = self.root().join(name);
        self.git(&["worktree", "add", "-q", "-b", name, &path.to_string_lossy()]);
        path
    }

    pub(crate) fn command_in(&self, directory: &Path, args: &[&str]) -> Command {
        let mut paths = vec![self.fake.clone()];
        paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        let mut command = Command::new(CLI);
        command
            .args(args)
            .current_dir(directory)
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env("HOME", self.root().join("home"))
            .env("AETHYME_HOST_STATE_DIR", &self.state)
            .env("AETHYME_HOST_CACHE_DIR", self.root().join("cache"))
            .env("AETHYME_ENV_SUPERVISOR_LINGER_SECONDS", "1")
            .env("AETHYME_ENV_SUPERVISOR_TICK_MS", "50")
            // An ephemeral port: the real one may be in use on this host.
            .env("AETHYME_ENV_PROXY_PORT", "0")
            .env("FIXTURE_SECRET", "s3cret")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .env_remove("XDG_STATE_HOME")
            .env_remove("XDG_CACHE_HOME")
            .env_remove("AETHYME_BROKER_DB")
            .env_remove("AETHYME_WORKTREE_ROOT")
            .env_remove("AETHYME_CONTAINER_RUNTIME")
            .env_remove("AETHYME_ENV_TIMINGS")
            .env_remove("CI")
            .stdin(Stdio::null());
        command
    }

    pub(crate) fn run_in(&self, directory: &Path, args: &[&str]) -> Output {
        self.command_in(directory, args).output().unwrap()
    }

    pub(crate) fn run(&self, args: &[&str]) -> Output {
        self.run_in(&self.repo, args)
    }

    /// Exit status and the one JSON object on stdout.
    pub(crate) fn json_in(&self, directory: &Path, args: &[&str]) -> (i32, Value) {
        let mut args = args.to_vec();
        args.push("--json");
        let output = self.run_in(directory, &args);
        let value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!("{args:?}: stdout is not one JSON object ({error}): {output:?}")
        });
        (output.status.code().unwrap(), value)
    }

    pub(crate) fn json(&self, args: &[&str]) -> (i32, Value) {
        self.json_in(&self.repo, args)
    }

    /// `env ...` that must succeed.
    pub(crate) fn ok_in(&self, directory: &Path, args: &[&str]) -> Value {
        let (code, value) = self.json_in(directory, args);
        assert_eq!(code, 0, "{args:?}: {value}");
        value
    }

    pub(crate) fn ok(&self, args: &[&str]) -> Value {
        self.ok_in(&self.repo, args)
    }

    /// `env ...` that must be refused with `code` and exit status `exit`.
    pub(crate) fn refused(&self, args: &[&str], exit: i32, code: &str) -> Value {
        let (status, value) = self.json(args);
        assert_eq!(value["code"], code, "{args:?}: {value}");
        assert_eq!(status, exit, "{args:?}: {value}");
        assert_eq!(value["schema"], "aethyme.env-error/v1", "{value}");
        value
    }

    /// `env up` with `args`, returning the new environment's id.
    pub(crate) fn up(&self, args: &[&str]) -> String {
        self.up_in(&self.repo, args)
    }

    pub(crate) fn up_in(&self, directory: &Path, args: &[&str]) -> String {
        let mut all = vec!["env", "up"];
        all.extend_from_slice(args);
        self.ok_in(directory, &all)["env_id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// The recorded environment, from `env status`.
    pub(crate) fn environment(&self, id: &str) -> Value {
        let value = self.ok(&["env", "status", id]);
        value["environment"].clone()
    }

    pub(crate) fn phase(&self, id: &str) -> String {
        self.environment(id)["phase"].as_str().unwrap().to_string()
    }

    /// Every engine call so far.
    pub(crate) fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.fake.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    pub(crate) fn forget_calls(&self) {
        let _ = std::fs::remove_file(self.fake.join("calls"));
    }

    /// The calls that start, stop or remove something.
    pub(crate) fn changes(&self) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|call| {
                let words: Vec<&str> = call.split(' ').collect();
                match words[0] {
                    "run" | "start" | "stop" | "rm" => true,
                    "compose" => ["up", "stop", "down"].iter().any(|v| words.contains(v)),
                    _ => false,
                }
            })
            .collect()
    }

    /// Ids of the containers that exist, without the two foreign ones.
    pub(crate) fn containers(&self) -> Vec<String> {
        let mut ids: Vec<String> = std::fs::read_dir(self.fake.join("c"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|id| !FOREIGN.contains(&id.as_str()))
            .collect();
        ids.sort();
        ids
    }

    pub(crate) fn assert_foreign_untouched(&self) {
        for (id, owner) in FOREIGN.iter().zip(["someone-else", ""]) {
            let file = self.fake.join("c").join(id);
            assert_eq!(std::fs::read_to_string(&file).unwrap(), owner, "{file:?}");
            assert!(
                !self
                    .calls()
                    .iter()
                    .any(|call| call.contains(*id) && !call.starts_with("inspect")),
                "a foreign container was named: {:?}",
                self.calls()
            );
        }
    }

    pub(crate) fn fail(&self, verb: &str, message: &str) {
        std::fs::write(self.fake.join(format!("fail-{verb}")), message).unwrap();
    }

    pub(crate) fn heal(&self, verb: &str) {
        std::fs::remove_file(self.fake.join(format!("fail-{verb}"))).unwrap();
    }

    /// What the hooks wrote so far.
    pub(crate) fn ran(&self) -> String {
        std::fs::read_to_string(self.root().join("ran")).unwrap_or_default()
    }

    /// The environment's private directory under the host state.
    pub(crate) fn directory(&self, env_id: &str) -> PathBuf {
        self.state.join("environments").join(env_id)
    }
}

pub(crate) fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// One compose component and one optional hooks component: nothing here needs
/// a second `docker run`.
pub(crate) const COMPOSE: &str = r#"
schema = 1
default_profile = "stack"
[engine]
default = "docker"
[pools.envs]
limit = 8

[[profiles]]
name = "stack"
units = 1
[[profiles.components]]
name = "stack"
runtime = "compose"
file = "compose.yml"
services = ["db"]
destroy = "echo destroy-stack >> '@RAN@'"
[[profiles.components]]
name = "extra"
runtime = "hooks"
optional = true
provision = "echo provision-extra >> '@RAN@'"
destroy = "echo destroy-extra >> '@RAN@'"
"#;

impl Fixture {
    /// Container ids recorded for `component` of an environment.
    pub(crate) fn recorded(&self, env_id: &str, component: &str) -> Vec<String> {
        let status = self.ok(&["env", "status", env_id]);
        status["components"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["component"] == component)
            .and_then(|c| c["identity"]["ids"].as_array())
            .unwrap_or_else(|| panic!("no containers recorded for {component}: {status}"))
            .iter()
            .map(|id| id.as_str().unwrap().to_string())
            .collect()
    }

    /// The only environment of the repository.
    pub(crate) fn only_environment(&self) -> String {
        let list = self.ok(&["env", "list"]);
        let environments = list["environments"].as_array().unwrap();
        assert_eq!(environments.len(), 1, "{list}");
        environments[0]["env_id"].as_str().unwrap().to_string()
    }

    pub(crate) fn no_environment(&self) {
        let list = self.ok(&["env", "list", "--all"]);
        assert_eq!(list["environments"], serde_json::json!([]), "{list}");
    }
}
