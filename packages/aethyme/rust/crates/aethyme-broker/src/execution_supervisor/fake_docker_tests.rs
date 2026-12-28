//! The executor's probe and image checks against a fake Docker CLI: what is
//! refused before anything is created. The fake answers only `context`,
//! `version`, `info` and `image inspect` and records every call.

use super::*;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

const ENDPOINT: &str = "unix:///fake/docker.sock";

/// The engine answers from files beside itself; `fail-<verb>` makes a verb
/// print that file to stderr and exit 1.
const SCRIPT: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "$*" >> "$here/calls"
[ "$1" = --host ] && shift 2
verb=$1
[ -f "$here/fail-$verb" ] && { cat "$here/fail-$verb" >&2; exit 1; }
[ -f "$here/$verb.json" ] && { cat "$here/$verb.json"; exit 0; }
echo "fake docker does not do: $*" >&2
exit 64
"#;

pub(crate) struct FakeDocker {
    pub(crate) dir: tempfile::TempDir,
}

pub(crate) fn pinned_image() -> String {
    format!("sha256:{}", "a".repeat(64))
}

impl FakeDocker {
    pub(crate) fn new() -> Self {
        let fake = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        std::fs::write(fake.cli(), SCRIPT).unwrap();
        std::fs::set_permissions(fake.cli(), std::fs::Permissions::from_mode(0o700)).unwrap();
        fake.answer("context", &serde_json::json!(ENDPOINT));
        fake.answer("version", &version());
        fake.answer("info", &info());
        fake.answer("image", &image_answer());
        fake
    }

    pub(crate) fn cli(&self) -> PathBuf {
        self.dir.path().join("docker")
    }

    pub(crate) fn answer(&self, verb: &str, value: &serde_json::Value) {
        self.raw(verb, value.to_string().as_bytes());
    }

    fn raw(&self, verb: &str, bytes: &[u8]) {
        std::fs::write(self.dir.path().join(format!("{verb}.json")), bytes).unwrap();
    }

    pub(crate) fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    pub(crate) fn executor(&self) -> DockerExecutor {
        DockerExecutor::probe_at(self.cli(), ENDPOINT).unwrap()
    }
}

fn version() -> serde_json::Value {
    serde_json::json!({"Os": "linux", "Arch": "amd64", "Version": "27.0", "ApiVersion": "1.46",
        "Components": [{"Name": "Engine"}]})
}

fn info() -> serde_json::Value {
    serde_json::json!({"id": "daemon-1", "kernel": "6.8", "cgroup": "2",
        "security": ["name=apparmor", "name=seccomp,profile=builtin"]})
}

fn image_answer() -> serde_json::Value {
    serde_json::json!([{"Id": pinned_image(), "Os": "linux", "Architecture": "amd64",
        "Config": {"Volumes": null}}])
}

/// `value` with one top-level field replaced.
fn with(mut value: serde_json::Value, key: &str, new: serde_json::Value) -> serde_json::Value {
    value[key] = new;
    value
}

fn refused(result: Result<DockerExecutor, SupervisorError>) -> String {
    match result {
        Ok(executor) => panic!("accepted: {executor:?}"),
        Err(error) => error.to_string(),
    }
}

#[test]
fn a_probe_describes_the_pinned_engine_and_only_reads_from_it() {
    let fake = FakeDocker::new();
    let executor = fake.executor();
    let runtime = executor.runtime();
    assert_eq!(runtime.endpoint, ENDPOINT);
    assert_eq!(
        (
            runtime.daemon_id.as_str(),
            runtime.engine.as_str(),
            runtime.api.as_str(),
            runtime.kernel.as_str(),
            runtime.architecture.as_str(),
        ),
        ("daemon-1", "27.0", "1.46", "6.8", "amd64")
    );
    assert_eq!(
        runtime.client,
        docker_digest(SCRIPT.as_bytes()),
        "the client is identified by its bytes"
    );
    assert!(runtime.id().starts_with("sha256:"));
    assert_eq!(executor.endpoint(), ENDPOINT);
    let calls = fake.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    for (call, verb) in calls.iter().zip(["version", "info"]) {
        assert!(
            call.starts_with(&format!("--host {ENDPOINT} {verb} --format")),
            "{call}"
        );
    }
}

fn docker_digest(bytes: &[u8]) -> String {
    format!("sha256:{}", ObjectDigest::of(bytes).hex())
}

#[test]
fn an_engine_without_the_required_isolation_is_refused() {
    let isolation = "unsupported executor: Linux cgroup2 with builtin seccomp required";
    for (verb, answer) in [
        ("version", with(version(), "Os", "windows".into())),
        ("version", with(version(), "Arch", "riscv64".into())),
        ("info", with(info(), "cgroup", "1".into())),
        (
            "info",
            with(
                info(),
                "security",
                serde_json::json!(["name=seccomp,profile=unconfined"]),
            ),
        ),
    ] {
        let fake = FakeDocker::new();
        fake.answer(verb, &answer);
        let error = refused(DockerExecutor::probe_at(fake.cli(), ENDPOINT));
        assert_eq!(error, isolation, "{verb} {answer}");
    }
    for (verb, field) in [("version", "Version"), ("info", "kernel")] {
        let fake = FakeDocker::new();
        let answer = if verb == "version" { version() } else { info() };
        fake.answer(verb, &with(answer, field, serde_json::Value::Null));
        assert_eq!(
            refused(DockerExecutor::probe_at(fake.cli(), ENDPOINT)),
            format!("unsupported executor: missing runtime {field}")
        );
    }
}

#[test]
fn an_engine_that_fails_or_answers_badly_gives_no_executor() {
    let fake = FakeDocker::new();
    std::fs::write(fake.dir.path().join("fail-version"), "daemon is down").unwrap();
    let error = refused(DockerExecutor::probe_at(fake.cli(), ENDPOINT));
    assert_eq!(
        error,
        "infrastructure deferred: Docker operation failed: daemon is down"
    );

    let fake = FakeDocker::new();
    fake.raw("version", &[0xff, 0xfe]);
    assert_eq!(
        refused(DockerExecutor::probe_at(fake.cli(), ENDPOINT)),
        "infrastructure deferred: non-UTF-8 Docker response"
    );

    let fake = FakeDocker::new();
    fake.raw("version", b"not json");
    assert!(matches!(
        DockerExecutor::probe_at(fake.cli(), ENDPOINT),
        Err(SupervisorError::Json(_))
    ));

    let fake = FakeDocker::new();
    fake.raw("version", &vec![b' '; 2 * 1024 * 1024]);
    // Refused by the size bound, whether the client had exited or not.
    assert!(matches!(
        DockerExecutor::probe_at(fake.cli(), ENDPOINT),
        Err(SupervisorError::Limit | SupervisorError::Infrastructure(_))
    ));
}

#[test]
fn only_an_absolute_cli_and_a_normalized_unix_endpoint_are_used() {
    let fake = FakeDocker::new();
    for result in [
        DockerExecutor::probe_at(PathBuf::from("docker"), ENDPOINT),
        DockerExecutor::probe(PathBuf::from("docker")),
    ] {
        assert_eq!(
            refused(result),
            "unsupported executor: absolute Docker CLI required"
        );
    }
    for endpoint in [
        "tcp://host:2375",
        "unix://relative.sock",
        "unix:///a/../docker.sock",
        "unix:///a/./docker.sock",
        "unix:///a//docker.sock",
        "unix:///a/docker.sock/",
        "unix:///a%2f.sock",
        "unix:///a.sock?x=1",
        "unix:///a.sock#x",
        "unix:///",
    ] {
        let error = refused(DockerExecutor::probe_at(fake.cli(), endpoint));
        assert!(
            error.contains("Unix") && error.starts_with("unsupported executor: "),
            "{endpoint}: {error}"
        );
    }
    assert!(fake.calls().is_empty(), "{:?}", fake.calls());
}

/// Run `name` again in a child whose `DOCKER_HOST` is `host`: the variable
/// is process-wide, so this process never changes its own.
fn in_child_with_docker_host(name: &str, host: Option<&str>) -> bool {
    const MARKER: &str = "AETHYME_FAKE_DOCKER_CHILD";
    if std::env::var_os(MARKER).is_some() {
        return false;
    }
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", name, "--test-threads=1", "--format=pretty"])
        .env(MARKER, "1")
        .env_remove("DOCKER_HOST");
    if let Some(host) = host {
        command.env("DOCKER_HOST", host);
    }
    let output = command.output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    true
}

#[test]
fn without_docker_host_the_endpoint_comes_from_the_cli_context() {
    if in_child_with_docker_host(
        "execution_supervisor::fake_docker::without_docker_host_the_endpoint_comes_from_the_cli_context",
        None,
    ) {
        return;
    }
    let fake = FakeDocker::new();
    fake.answer("context", &serde_json::json!("unix:///from/context.sock"));
    let executor = DockerExecutor::probe(fake.cli()).unwrap();
    assert_eq!(executor.endpoint(), "unix:///from/context.sock");

    fake.answer("context", &serde_json::json!("ssh://elsewhere"));
    assert_eq!(
        refused(DockerExecutor::probe(fake.cli())),
        "unsupported executor: Local Unix Docker endpoint required"
    );

    std::fs::write(fake.dir.path().join("fail-context"), "no context").unwrap();
    assert_eq!(
        refused(DockerExecutor::probe(fake.cli())),
        "infrastructure deferred: Docker context inspection failed"
    );
}

#[test]
fn a_remote_docker_host_is_refused_before_the_cli_runs() {
    if in_child_with_docker_host(
        "execution_supervisor::fake_docker::a_remote_docker_host_is_refused_before_the_cli_runs",
        Some("tcp://remote:2375"),
    ) {
        return;
    }
    let fake = FakeDocker::new();
    assert_eq!(
        refused(DockerExecutor::probe(fake.cli())),
        "unsupported executor: Local Unix Docker endpoint required"
    );
    assert!(fake.calls().is_empty(), "{:?}", fake.calls());
}

fn policy(executor: &DockerExecutor, root: &Path) -> crate::execution_resources::ResourcePolicy {
    crate::execution_resources::ResourcePolicy {
        host_state: root.join("resources.db"),
        temporary_root: root.to_path_buf(),
        runtime: executor.runtime().id(),
        daemon: executor.runtime().daemon_id.clone(),
        meter_image: pinned_image(),
        memory_mib: 2048,
        disk_mib: 2048,
        process_slots: 1024,
        job_slots: 2,
        host_floor_bytes: 1,
        daemon_floor_bytes: 1,
    }
}

#[test]
fn resources_are_attached_only_for_this_runtime_and_the_pinned_image() {
    let fake = FakeDocker::new();
    let root = tempfile::tempdir().unwrap();
    let executor = fake.executor();
    assert!(executor.optional_temporary_root().is_none());
    assert_eq!(
        executor.resource_policy().unwrap_err().to_string(),
        "infrastructure deferred: explicit host resource policy required"
    );

    for change in ["runtime", "daemon"] {
        let executor = fake.executor();
        let mut wrong = policy(&executor, root.path());
        match change {
            "runtime" => wrong.runtime = pinned_image(),
            _ => wrong.daemon = "daemon-2".into(),
        }
        assert_eq!(
            refused(executor.with_resources(wrong)),
            "unsupported executor: resource policy/runtime mismatch"
        );
    }
    assert!(
        !fake.calls().iter().any(|call| call.contains(" image ")),
        "a mismatched policy inspects nothing"
    );

    let wrong_image = "unsupported executor: image identity, architecture or implicit volumes";
    let image = |key: &str, value: serde_json::Value| {
        serde_json::json!([with(image_answer()[0].clone(), key, value)])
    };
    for (answer, expected) in [
        (
            serde_json::json!([]),
            "unsupported executor: missing pinned image",
        ),
        (image("Id", "sha256:other".into()), wrong_image),
        (image("Os", "windows".into()), wrong_image),
        (image("Architecture", "arm64".into()), wrong_image),
        (
            image("Config", serde_json::json!({"Volumes": {"/data": {}}})),
            wrong_image,
        ),
    ] {
        fake.answer("image", &answer);
        let executor = fake.executor();
        let asked = policy(&executor, root.path());
        assert_eq!(
            refused(executor.with_resources(asked)),
            expected,
            "{answer}"
        );
    }

    fake.answer("image", &image_answer());
    let executor = fake.executor();
    let asked = policy(&executor, root.path());
    let executor = executor.with_resources(asked).unwrap();
    assert_eq!(executor.optional_temporary_root(), Some(root.path()));
    assert_eq!(executor.resource_policy().unwrap().daemon, "daemon-1");
}

#[test]
fn recovery_is_refused_when_the_engine_is_not_the_one_probed() {
    let fake = FakeDocker::new();
    let root = tempfile::tempdir().unwrap();
    let executor = fake.executor();
    let asked = policy(&executor, root.path());
    let executor = executor.with_resources(asked).unwrap();
    fake.answer("info", &with(info(), "kernel", "6.9".into()));
    let before = fake.calls().len();
    assert_eq!(
        executor.recover_resources("run-1").unwrap_err().to_string(),
        "unsupported executor: recovery runtime drift"
    );
    let after = fake.calls().split_off(before);
    assert_eq!(after.len(), 2, "only the probe ran: {after:?}");
}
