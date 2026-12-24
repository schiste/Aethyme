//! What onboarding detects in a repository: its commands, entrypoints and the
//! primary one of each kind.

mod support;

use aethyme_enhance::onboarding::build_onboarding_artifact;
use aethyme_enhance::pyjson::Value;
use support::Scratch;

fn repository(label: &str, files: &[(&str, &str)]) -> Scratch {
    let repo = Scratch::new(label);
    for (path, contents) in files {
        repo.write(path, contents);
    }
    repo
}

fn artifact(repo: &Scratch) -> Value {
    build_onboarding_artifact(repo.path()).unwrap()
}

fn text(value: &Value, key: &str) -> String {
    value.get(key).map(Value::py_str).unwrap_or_default()
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map_or(&[], |items| items)
}

/// `(kind, command)` of every detected command.
fn commands(artifact: &Value) -> Vec<(String, String)> {
    list(artifact, "commands")
        .iter()
        .map(|command| (text(command, "kind"), text(command, "command")))
        .collect()
}

fn assert_commands(artifact: &Value, expected: &[(&str, &str)]) {
    let found = commands(artifact);
    for (kind, command) in expected {
        assert!(
            found.iter().any(|(k, c)| k == kind && c == command),
            "{kind} `{command}` missing from {found:?}"
        );
    }
}

fn primary(artifact: &Value, kind: &str) -> String {
    text(artifact.get("primary_commands").unwrap(), kind)
}

/// `(role, path)` of every detected entrypoint.
fn entrypoints(artifact: &Value) -> Vec<(String, String)> {
    list(artifact, "entrypoints")
        .iter()
        .map(|entry| (text(entry, "role"), text(entry, "path")))
        .collect()
}

fn assert_entrypoints(artifact: &Value, expected: &[(&str, &str)]) {
    let found = entrypoints(artifact);
    for (role, path) in expected {
        assert!(
            found.iter().any(|(r, p)| r == role && p == path),
            "{role} `{path}` missing from {found:?}"
        );
    }
}

#[test]
fn package_scripts_become_commands_under_the_lockfiles_manager() {
    let scripts = r#"{"scripts": {"test": "v", "lint": "e", "dev": "v", "build": "b",
        "start": "s", "test:unit": "u", "test:integration": "i"}}"#;
    for (label, lockfiles, install, run) in [
        (
            "pnpm",
            &["pnpm-lock.yaml"][..],
            "pnpm install --frozen-lockfile",
            "pnpm",
        ),
        ("npm", &["package-lock.json"][..], "npm install", "npm run"),
        ("yarn", &["yarn.lock"][..], "yarn install", "yarn"),
        (
            "berry",
            &["yarn.lock", ".yarnrc.yml"][..],
            "yarn install --immutable",
            "yarn",
        ),
    ] {
        let repo = repository(label, &[("package.json", scripts)]);
        for lockfile in lockfiles {
            repo.write(lockfile, "");
        }
        let artifact = artifact(&repo);
        assert_commands(
            &artifact,
            &[
                ("install", install),
                ("fast_test", &format!("{run} test")),
                ("fast_test", &format!("{run} test:unit")),
                ("full_test", &format!("{run} test:integration")),
                ("lint", &format!("{run} lint")),
                ("build", &format!("{run} build")),
                ("dev", &format!("{run} dev")),
            ],
        );
        assert_eq!(primary(&artifact, "install"), install, "{label}");
    }
}

#[test]
fn package_fields_and_scripts_become_entrypoints() {
    let repo = repository(
        "package-entry",
        &[
            (
                "package.json",
                r#"{"main": "./src/index.js", "bin": {"a": "bin/a.js", "b": 3, "c": "gone.js"},
                    "scripts": {"start": "s", "worker": "w", "test": "t", "dev": "d"}}"#,
            ),
            ("src/index.js", ""),
            ("bin/a.js", ""),
        ],
    );
    assert_entrypoints(
        &artifact(&repo),
        &[
            ("app", "src/index.js"),
            ("cli", "bin/a.js"),
            ("app", "package.json:scripts.dev"),
            ("worker", "package.json:scripts.worker"),
            ("test", "package.json:scripts.test"),
        ],
    );
    let single = repository(
        "package-bin",
        &[("package.json", r#"{"bin": "cli.js"}"#), ("cli.js", "")],
    );
    assert_entrypoints(&artifact(&single), &[("cli", "cli.js")]);
}

#[test]
fn make_and_just_targets_become_commands() {
    let targets = "# c: no\n.PHONY: test\ninstall:\n\tpip:\nlint:\ndev:\nbuild: dev\n\
                   test:\ntest-all:\nnot a: target\n";
    let repo = repository("make", &[("Makefile", targets)]);
    let made = artifact(&repo);
    for (kind, target) in [
        ("install", "install"),
        ("lint", "lint"),
        ("dev", "dev"),
        ("build", "build"),
        ("fast_test", "test"),
        ("full_test", "test-all"),
    ] {
        assert_commands(&made, &[(kind, &format!("make {target}"))]);
    }
    repo.write("justfile", targets);
    let both = artifact(&repo);
    assert_commands(
        &both,
        &[
            ("install", "just install"),
            ("fast_test", "just test"),
            ("full_test", "just test-all"),
        ],
    );
    assert_eq!(primary(&both, "fast_test"), "just test");
}

#[test]
fn language_manifests_bring_their_usual_commands() {
    let python = repository("python", &[("pyproject.toml", ""), ("app/main.py", "")]);
    assert_commands(
        &artifact(&python),
        &[
            ("fast_test", "pytest"),
            ("lint", "ruff check ."),
            ("install", "python -m pip install -e ."),
        ],
    );
    let php = repository(
        "php",
        &[(
            "composer.json",
            r#"{"scripts": {"test": "t", "lint": "l"}}"#,
        )],
    );
    assert_commands(
        &artifact(&php),
        &[
            ("install", "composer install"),
            ("fast_test", "composer test"),
            ("lint", "composer lint"),
        ],
    );
    let rust = repository(
        "rust",
        &[
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
            ("src/lib.rs", ""),
            ("src/main.rs", ""),
            ("crates/demo/Cargo.toml", "[package]\nname = \"inner\"\n"),
            ("crates/demo/src/bin/tool.rs", ""),
        ],
    );
    let rust = artifact(&rust);
    assert_commands(
        &rust,
        &[
            ("build", "cargo build"),
            ("fast_test", "cargo test"),
            ("dev", "cargo run"),
        ],
    );
    assert_entrypoints(
        &rust,
        &[
            ("cli", "src/lib.rs"),
            ("app", "src/main.rs"),
            ("cli", "crates/demo/src/bin/tool.rs"),
        ],
    );
}

#[test]
fn a_procfile_names_commands_and_processes() {
    let repo = repository(
        "procfile",
        &[
            (
                "Procfile",
                "# comment\n\nnonsense\nweb: python ./server.py --port 1\n\
                 worker: run jobs\ntest: check\nconsole: -q\n",
            ),
            ("server.py", ""),
            ("jobs/a.py", ""),
        ],
    );
    let artifact = artifact(&repo);
    assert_commands(&artifact, &[("dev", "python ./server.py --port 1")]);
    assert_entrypoints(
        &artifact,
        &[
            ("app", "Procfile:web"),
            ("app", "server.py"),
            ("worker", "Procfile:worker"),
            ("worker", "jobs"),
            ("test", "Procfile:test"),
            ("cli", "Procfile:console"),
        ],
    );
}

#[test]
fn a_compose_test_service_is_a_fast_test() {
    let repo = repository("compose", &[("compose.yaml", "services:\n  tests:\n")]);
    let artifact = artifact(&repo);
    assert_commands(
        &artifact,
        &[("fast_test", "docker compose -f compose.yaml run --rm tests")],
    );
    assert_entrypoints(&artifact, &[("test", "compose.yaml:tests")]);
}

#[test]
fn workflows_supply_commands_only_without_any_workspace() {
    let workflow = "run: |\n  pnpm test\n  npm test\n  cargo test\n  pytest\n  \
                    ruff check .\n  cargo clippy\n  cargo build\n";
    let repo = repository(
        "workflows",
        &[
            (".github/workflows/ci.yml", workflow),
            (".github/workflows/notes.txt", "pytest"),
        ],
    );
    assert_commands(
        &artifact(&repo),
        &[
            ("fast_test", "pytest"),
            ("fast_test", "cargo test"),
            ("lint", "cargo clippy"),
            ("build", "cargo build"),
        ],
    );
}

#[test]
fn unreadable_manifests_are_errors() {
    let repo = repository("broken", &[("Makefile", "")]);
    std::fs::write(repo.path().join("Makefile"), [0xff_u8]).unwrap();
    assert!(build_onboarding_artifact(repo.path())
        .unwrap_err()
        .contains("Makefile"));
}

#[test]
fn compose_services_become_entrypoints() {
    let repo = repository(
        "services",
        &[(
            "docker-compose.yml",
            "services:\n  app:\n  web:\n  server:\n  worker:\n  test:\n",
        )],
    );
    let artifact = artifact(&repo);
    assert_commands(
        &artifact,
        &[("dev", "docker compose -f docker-compose.yml up")],
    );
    assert_entrypoints(
        &artifact,
        &[
            ("app", "docker-compose.yml:app"),
            ("worker", "docker-compose.yml:worker"),
            ("test", "docker-compose.yml:test"),
        ],
    );
}
