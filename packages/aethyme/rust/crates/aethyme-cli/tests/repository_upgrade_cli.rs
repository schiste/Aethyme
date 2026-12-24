use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use aethyme_broker::{
    AdoptMode, AdoptOptions, Broker, BrokerStore, GitRepo, NewSession, RepositoryContract,
    SessionOrigin, SessionStatus, hooks,
};
use aethyme_testkit::{aethyme_bin, tmp_dir};
use serde_json::Value;
use sha2::{Digest, Sha256};

fn repository(root: &Path) -> PathBuf {
    let repo = root.join("repo");
    fs::create_dir(&repo).unwrap();
    fs::write(root.join("empty-git-config"), "").unwrap();
    let initialized = git_command(&repo)
        .args(["init", "-b", "main"])
        .output()
        .unwrap();
    assert!(initialized.status.success());
    commit_all(&repo, "initial");
    repo
}

fn command(repo: &Path) -> Command {
    let mut command = Command::new(aethyme_bin());
    command
        .current_dir(repo)
        .env_remove("AETHYME_ROOT")
        .env("XDG_CONFIG_HOME", repo.join("empty-config"))
        .env(
            "AETHYME_CHAU7_MCP_BRIDGE",
            "/__aethyme_test_no_chau7_bridge__",
        );
    isolate_fixture_git_environment(&mut command, repo);
    command
}

fn isolate_fixture_git_environment(command: &mut Command, repo: &Path) {
    clear_inherited_git_environment(command);

    let fixture_home = repo.parent().expect("fixture repo has a temp root");
    command
        .env("HOME", fixture_home)
        .env("GIT_CONFIG_GLOBAL", fixture_home.join("empty-git-config"))
        .env("GIT_CONFIG_NOSYSTEM", "1");
}

fn clear_inherited_git_environment(command: &mut Command) {
    for (name, _) in std::env::vars_os() {
        if name
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            command.env_remove(name);
        }
    }
}

fn git_command(repo: &Path) -> Command {
    let mut command = Command::new("git");
    command.current_dir(repo);
    isolate_fixture_git_environment(&mut command, repo);
    command
}

fn commit_all(repo: &Path, message: &str) {
    let added = git_command(repo).args(["add", "-A"]).output().unwrap();
    assert!(added.status.success());
    let committed = git_command(repo)
        .args([
            "-c",
            "user.name=Aethyme Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "--allow-empty",
            "-m",
            message,
        ])
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(
        committed.status.success(),
        "{}",
        String::from_utf8_lossy(&committed.stderr)
    );
}

fn run(repo: &Path, args: &[&str]) -> Output {
    command(repo).args(args).output().unwrap()
}

#[test]
fn repository_fixture_git_children_ignore_host_global_excludes() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    let settings = repo.join(".claude/settings.local.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(&settings, "{}\n").unwrap();

    let hostile_ignore = temp.path().join("hostile-ignore");
    fs::write(&hostile_ignore, "**/.claude/settings.local.json\n").unwrap();
    let hostile_config = temp.path().join("hostile-git-config");
    fs::write(
        &hostile_config,
        "[core]\n\texcludesFile = ~/hostile-ignore\n",
    )
    .unwrap();

    let mut host_configured = Command::new("git");
    clear_inherited_git_environment(&mut host_configured);
    host_configured
        .args(["check-ignore", "-q", "--", ".claude/settings.local.json"])
        .current_dir(&repo)
        .env("HOME", temp.path())
        .env("GIT_CONFIG_GLOBAL", &hostile_config)
        .env("GIT_CONFIG_NOSYSTEM", "1");
    let host_result = host_configured.output().unwrap();
    assert!(
        host_result.status.success(),
        "positive control: hostile global excludes file must ignore the generated settings file"
    );

    let mut isolated = Command::new("git");
    isolated
        .args(["check-ignore", "-q", "--", ".claude/settings.local.json"])
        .current_dir(&repo)
        .env("HOME", temp.path())
        .env("GIT_CONFIG_GLOBAL", &hostile_config)
        .env("GIT_CONFIG_NOSYSTEM", "1");
    isolate_fixture_git_environment(&mut isolated, &repo);
    let isolated_result = isolated.output().unwrap();
    assert_eq!(
        isolated_result.status.code(),
        Some(1),
        "fixture Git environment must ignore the host global excludes file; stderr: {}",
        String::from_utf8_lossy(&isolated_result.stderr)
    );
}

fn old_canonical_deployment(repo: &Path) {
    let deployed = run(repo, &["deploy", "--repo", repo.to_str().unwrap()]);
    assert!(
        deployed.status.success(),
        "{}",
        String::from_utf8_lossy(&deployed.stderr)
    );
    fs::remove_file(repo.join(".aethyme/repository.json")).unwrap();
    commit_all(repo, "deploy old repository contract");
}

fn adopt_legacy_session(repo: &Path) -> i64 {
    let mut broker = Broker::open(repo).unwrap();
    broker
        .adopt_with_options(
            repo,
            Some("legacy session"),
            AdoptOptions {
                mode: AdoptMode::New,
                sync_integration: false,
                planned_paths: Vec::new(),
            },
            None,
        )
        .unwrap()
        .session
        .id
}

fn register_version_pinned_session(repo: &Path, version: &str) -> i64 {
    let checkout = GitRepo::discover(repo).unwrap();
    let head = git_stdout(repo, &["rev-parse", "HEAD"]);
    BrokerStore::open_in_repo(repo)
        .unwrap()
        .register_session(&NewSession {
            worktree_path: checkout.root().to_string_lossy().into_owned(),
            branch: git_stdout(repo, &["branch", "--show-current"]),
            origin: SessionOrigin::Adopted,
            task: Some("session accepted before Homebrew update".into()),
            diff_base: Some(head.clone()),
            adoption_base: Some(head),
            adopted_head: None,
            repository_contract: Some(RepositoryContract {
                repository_schema: None,
                deployment_state_digest: "a".repeat(64),
                aethyme_version: version.into(),
                gate_definition_digest: None,
                backfilled: false,
            }),
            pid: None,
            command: None,
            log_path: None,
            agent_identity: None,
        })
        .unwrap()
        .id
}

fn json(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn write_resolutions(root: &Path, name: &str, resolutions: Value) -> PathBuf {
    let path = root.join(name);
    fs::write(
        &path,
        serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": 1,
            "resolutions": resolutions,
        }))
        .unwrap(),
    )
    .unwrap();
    path
}

#[test]
fn upgrade_proposal_fetches_only_the_pinned_commit_without_changing_the_plan() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    fs::write(repo.join("removed-history.txt"), "historical content\n").unwrap();
    commit_all(&repo, "add historical content");
    let historical_head = git_stdout(&repo, &["rev-parse", "HEAD"]);
    fs::remove_file(repo.join("removed-history.txt")).unwrap();
    commit_all(&repo, "remove historical content");
    old_canonical_deployment(&repo);
    fs::write(repo.join("private-notes.txt"), "uncommitted user content\n").unwrap();
    let head = git_stdout(&repo, &["rev-parse", "HEAD"]);
    let before = json(&run(&repo, &["upgrade", "plan", "--json"]));

    git(&repo, &["branch", "unrelated-history", &historical_head]);
    git(&repo, &["tag", "historical-tag", &historical_head]);
    let refs_before = git_stdout(&repo, &["show-ref"]);
    let dirty_before = git_stdout(&repo, &["status", "--porcelain=v1"]);
    let trace = temp.path().join("proposal-git-trace.jsonl");
    let output = command(&repo)
        .args(["upgrade", "plan", "--json"])
        .env("GIT_TRACE2_EVENT", &trace)
        .output()
        .unwrap();
    let after = json(&output);
    assert_eq!(before, after, "unrelated history must not change the plan");
    assert_eq!(git_stdout(&repo, &["show-ref"]), refs_before);
    assert_eq!(
        git_stdout(&repo, &["status", "--porcelain=v1"]),
        dirty_before
    );
    assert_eq!(git_stdout(&repo, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        fs::read_to_string(repo.join("private-notes.txt")).unwrap(),
        "uncommitted user content\n"
    );
    let starts = fs::read_to_string(trace)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|event| event["event"] == "start")
        .map(|event| event["argv"].as_array().unwrap().clone())
        .collect::<Vec<_>>();
    let fetches = starts
        .iter()
        .filter(|argv| argv.get(3).is_some_and(|arg| arg == "fetch"))
        .collect::<Vec<_>>();
    assert_eq!(fetches.len(), 1, "materialize the proposal with one fetch");
    assert_eq!(
        fetches[0][1..],
        vec![
            serde_json::json!("-c"),
            serde_json::json!("core.hooksPath=/dev/null"),
            serde_json::json!("fetch"),
            serde_json::json!("--quiet"),
            serde_json::json!("--depth=1"),
            serde_json::json!("--no-tags"),
            serde_json::json!("--no-write-commit-graph"),
            serde_json::json!("--no-recurse-submodules"),
            serde_json::json!("--"),
            // The implementation canonicalizes the local repository before
            // fetching; on macOS /var can be a symlink to /private/var.
            serde_json::json!(fs::canonicalize(&repo).unwrap()),
            serde_json::json!(head),
        ]
    );
    assert!(
        starts
            .iter()
            .all(|argv| argv.get(1).is_none_or(|arg| arg != "clone")),
        "proposal must not import all refs and historical objects"
    );
}

#[test]
fn upgrade_proposal_accepts_a_shallow_source() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let shallow = temp.path().join("shallow source with spaces");
    let cloned = Command::new("git")
        .args(["clone", "--quiet", "--no-local", "--depth=1"])
        .arg(&repo)
        .arg(&shallow)
        .output()
        .unwrap();
    assert!(
        cloned.status.success(),
        "{}",
        String::from_utf8_lossy(&cloned.stderr)
    );
    assert_eq!(
        git_stdout(&shallow, &["rev-parse", "--is-shallow-repository"]),
        "true"
    );
    git(&shallow, &["checkout", "--quiet", "--detach", "HEAD"]);
    assert!(git_stdout(&shallow, &["branch", "--show-current"]).is_empty());
    let before = git_stdout(&shallow, &["status", "--porcelain=v1"]);
    let plan = json(&run(&shallow, &["upgrade", "plan", "--json"]));
    assert_eq!(
        plan["repository_head"],
        git_stdout(&repo, &["rev-parse", "HEAD"])
    );
    assert_eq!(plan["safe"], true);
    assert_eq!(plan["from_schema"], 0);
    assert_eq!(plan["to_schema"], 1);
    assert_eq!(git_stdout(&shallow, &["status", "--porcelain=v1"]), before);
}

#[test]
fn upgrade_proposal_preserves_sha256_object_format() {
    let temp = tmp_dir();
    let repo = temp.path().join("sha256");
    let initialized = Command::new("git")
        .args(["init", "--quiet", "--object-format=sha256", "-b", "main"])
        .arg(&repo)
        .output()
        .unwrap();
    assert!(
        initialized.status.success(),
        "{}",
        String::from_utf8_lossy(&initialized.stderr)
    );
    fs::create_dir(repo.join(".aethyme")).unwrap();
    fs::write(
        repo.join(".aethyme/repository.json"),
        r#"{"schema_version":1,"applied_migrations":["repository-deployment-v1"]}"#,
    )
    .unwrap();
    commit_all(&repo, "seed sha256 repository");
    let head = git_stdout(&repo, &["rev-parse", "HEAD"]);
    assert_eq!(head.len(), 64);
    let plan = json(&run(&repo, &["upgrade", "plan", "--json"]));
    assert_eq!(plan["repository_head"], head);
    assert_eq!(plan["safe"], true);
    assert_eq!(
        git_stdout(&repo, &["rev-parse", "--show-object-format"]),
        "sha256"
    );
}

#[test]
fn canonical_upgrade_is_read_only_then_digest_bound_and_verifiable() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);

    let before = run(&repo, &["upgrade", "plan", "--json"]);
    let plan = json(&before);
    assert_eq!(plan["schema_version"], 5);
    assert_eq!(plan["from_schema"], 0);
    assert_eq!(plan["to_schema"], 1);
    assert_eq!(plan["safe"], true);
    assert_eq!(plan["applied"], false);
    assert_eq!(plan["compatibility"]["capability"], "upgrade");
    assert_eq!(plan["compatibility"]["allowed"], true);
    assert!(plan["active_sessions"].as_array().unwrap().is_empty());
    assert_eq!(
        plan["existing_managed_state_digest"]
            .as_str()
            .unwrap()
            .len(),
        64
    );
    assert_eq!(plan["diff_sha256"].as_str().unwrap().len(), 64);
    assert_eq!(
        plan["migrations"],
        serde_json::json!(["repository-deployment-v1"])
    );
    assert_eq!(git_status(&repo), "");
    assert!(!String::from_utf8_lossy(&before.stdout).contains(repo.to_string_lossy().as_ref()));
    assert!(
        plan["examined_paths"]
            .as_array()
            .unwrap()
            .iter()
            .any(|path| path == "AGENTS.md")
    );
    let exact_writes = plan["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|change| change["action"] != "unchanged")
        .map(|change| change["path"].clone())
        .collect::<Vec<_>>();
    assert_eq!(plan["planned_paths"], Value::Array(exact_writes));
    for change in plan["changes"].as_array().unwrap() {
        assert!(change.get("before_sha256").is_some());
        assert!(change.get("after_sha256").is_some());
        assert!(change.get("file_mode").is_some());
        assert!(change.get("ownership").is_some());
        assert!(change.get("requires_resolution").is_some());
    }

    let rejected = run(
        &repo,
        &["upgrade", "apply", "--confirm", &"0".repeat(64), "--json"],
    );
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("changed after review"));
    assert_eq!(git_status(&repo), "");

    let digest = plan["plan_digest"].as_str().unwrap();
    let applied = run(&repo, &["upgrade", "apply", "--confirm", digest, "--json"]);
    let report = json(&applied);
    assert_eq!(report["applied"], true);
    assert_eq!(report["from_schema"], 0);
    assert_eq!(
        report["migrations"],
        serde_json::json!(["repository-deployment-v1"])
    );
    assert_eq!(report["plan_digest"], digest);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(repo.join(".aethyme/repository.json")).unwrap())
            .unwrap()["schema_version"],
        1
    );

    let verified = run(
        &repo,
        &["deploy", "verify", "--repo", repo.to_str().unwrap()],
    );
    assert!(
        verified.status.success(),
        "{}",
        String::from_utf8_lossy(&verified.stderr)
    );
}

#[test]
fn customized_policies_block_until_every_resolution_is_explicit() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let custom_agents = format!(
        "{}\n## Maintainer-owned release process\nKeep this paragraph.\n",
        fs::read_to_string(repo.join("AGENTS.md"))
            .unwrap()
            .trim_end()
    );
    fs::write(repo.join("AGENTS.md"), &custom_agents).unwrap();
    let custom_gates = "# Maintainer gate policy\n\
                        repository_policy = \"keep\"\n\n\
                        [[gate]]\n\
                        name = \"maintainer-check\"\n\
                        command = \"true\"\n";
    fs::write(repo.join(".aethyme/gates.toml"), custom_gates).unwrap();
    commit_all(&repo, "customize repository policy");

    let blocked = json(&run(&repo, &["upgrade", "plan", "--json"]));
    assert_eq!(blocked["safe"], false);
    assert!(
        blocked["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|blocker| {
                blocker
                    .as_str()
                    .unwrap()
                    .contains("customized policy AGENTS.md requires an explicit")
            })
    );
    assert!(
        blocked["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|blocker| {
                blocker
                    .as_str()
                    .unwrap()
                    .contains("customized policy .aethyme/gates.toml requires an explicit")
            })
    );
    assert_eq!(git_status(&repo), "");

    let partial = write_resolutions(
        temp.path(),
        "partial-resolutions.json",
        serde_json::json!({"AGENTS.md": "preserve"}),
    );
    let partial_plan = json(&run(
        &repo,
        &[
            "upgrade",
            "plan",
            "--resolution-file",
            partial.to_str().unwrap(),
            "--json",
        ],
    ));
    assert_eq!(partial_plan["safe"], false);

    let resolutions = write_resolutions(
        temp.path(),
        "resolutions.json",
        serde_json::json!({
            "AGENTS.md": "preserve",
            ".aethyme/gates.toml": "merge"
        }),
    );
    let planned = json(&run(
        &repo,
        &[
            "upgrade",
            "plan",
            "--resolution-file",
            resolutions.to_str().unwrap(),
            "--json",
        ],
    ));
    assert_eq!(planned["safe"], true);
    assert_eq!(planned["customizations"][0]["classification"], "customized");
    assert_eq!(planned["customizations"][0]["resolution"], "preserve");
    assert_eq!(planned["customizations"][2]["classification"], "customized");
    assert_eq!(planned["customizations"][2]["resolution"], "merge");

    let digest = planned["plan_digest"].as_str().unwrap();
    let applied = run(
        &repo,
        &[
            "upgrade",
            "apply",
            "--resolution-file",
            resolutions.to_str().unwrap(),
            "--confirm",
            digest,
            "--json",
        ],
    );
    assert_eq!(json(&applied)["applied"], true);
    assert_eq!(
        fs::read_to_string(repo.join("AGENTS.md")).unwrap(),
        custom_agents
    );
    let gates = fs::read_to_string(repo.join(".aethyme/gates.toml")).unwrap();
    assert!(gates.contains("# Maintainer gate policy"));
    assert!(gates.contains("repository_policy = \"keep\""));
    assert!(gates.contains("schema = 1"));
}

#[test]
fn managed_policy_blocks_update_without_replacing_surrounding_text() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    for relative in ["AGENTS.md", "CLAUDE.md"] {
        let generated = fs::read_to_string(repo.join(relative)).unwrap();
        fs::write(
            repo.join(relative),
            format!(
                "Maintainer preface\n\n<!-- AETHYME:BEGIN generated -->\n{}<!-- AETHYME:END generated -->\n\nMaintainer appendix\n",
                generated
            ),
        )
        .unwrap();
    }
    commit_all(&repo, "wrap generated policies in managed blocks");

    let planned = json(&run(&repo, &["upgrade", "plan", "--json"]));
    assert_eq!(planned["safe"], true);
    assert!(
        planned["customizations"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| {
                item["path"] == ".aethyme/gates.toml" || item["classification"] == "managed_block"
            })
    );
    let digest = planned["plan_digest"].as_str().unwrap();
    let applied = run(&repo, &["upgrade", "apply", "--confirm", digest, "--json"]);
    assert_eq!(json(&applied)["applied"], true);

    for relative in ["AGENTS.md", "CLAUDE.md"] {
        let policy = fs::read_to_string(repo.join(relative)).unwrap();
        assert!(policy.starts_with("Maintainer preface\n\n"));
        assert!(policy.ends_with("\n\nMaintainer appendix\n"));
        assert_eq!(
            policy.matches("<!-- AETHYME:BEGIN generated -->").count(),
            1
        );
        assert_eq!(policy.matches("<!-- AETHYME:END generated -->").count(), 1);
    }
}

#[test]
fn canonical_upgrade_only_appends_the_managed_gitignore_block() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    let maintainer_rules = "target/\n.env\n# keep this ordering\n";
    fs::write(
        repo.join(".gitignore"),
        format!(
            "{maintainer_rules}\n# aethyme-broker:begin (managed block — do not edit inside)\n\
             .aethyme/broker.db*\n\
             .aethyme/logs/\n\
             .aethyme/worktrees/\n\
             # aethyme-broker:end\n"
        ),
    )
    .unwrap();
    commit_all(&repo, "add maintainer ignore policy");
    old_canonical_deployment(&repo);

    let plan = json(&run(&repo, &["upgrade", "plan", "--json"]));
    assert_eq!(plan["safe"], true);
    let repeated = json(&run(&repo, &["upgrade", "plan", "--json"]));
    assert_eq!(
        plan, repeated,
        "identical committed input must plan identically"
    );
    let digest = plan["plan_digest"].as_str().unwrap();
    let applied = run(&repo, &["upgrade", "apply", "--confirm", digest, "--json"]);
    assert_eq!(json(&applied)["applied"], true);

    let updated = fs::read_to_string(repo.join(".gitignore")).unwrap();
    assert!(updated.starts_with(maintainer_rules));
    assert_eq!(updated.matches("# aethyme-broker:begin").count(), 1);
    assert_eq!(updated.matches("# aethyme-broker:end").count(), 1);
    assert!(updated.contains(".aethyme/reports/"));
}

#[test]
fn preserve_merge_and_replace_are_digest_bound_and_replace_is_never_implicit() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    fs::write(repo.join("AGENTS.md"), "maintainer-only policy\n").unwrap();
    fs::write(repo.join("CLAUDE.md"), "maintainer-only claude policy\n").unwrap();
    commit_all(&repo, "replace generated policy with maintainer policy");

    let mut digests = Vec::new();
    for choice in ["preserve", "merge", "replace"] {
        let resolutions = write_resolutions(
            temp.path(),
            &format!("{choice}.json"),
            serde_json::json!({"AGENTS.md": choice, "CLAUDE.md": choice}),
        );
        let plan = json(&run(
            &repo,
            &[
                "upgrade",
                "plan",
                "--resolution-file",
                resolutions.to_str().unwrap(),
                "--json",
            ],
        ));
        assert_eq!(plan["safe"], true);
        digests.push(plan["plan_digest"].as_str().unwrap().to_string());
    }
    assert_ne!(digests[0], digests[1]);
    assert_ne!(digests[1], digests[2]);
    assert_ne!(digests[0], digests[2]);

    let replace = temp.path().join("replace.json");
    let applied = run(
        &repo,
        &[
            "upgrade",
            "apply",
            "--resolution-file",
            replace.to_str().unwrap(),
            "--confirm",
            &digests[2],
            "--json",
        ],
    );
    assert_eq!(json(&applied)["applied"], true);
    let agents = fs::read_to_string(repo.join("AGENTS.md")).unwrap();
    assert!(!agents.contains("maintainer-only policy"));
    assert!(agents.contains("<!-- AETHYME:BEGIN generated -->"));
}

#[test]
fn migration_diff_is_exact_local_and_separate_from_json() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);

    let structured = run(&repo, &["upgrade", "plan", "--repo", ".", "--json"]);
    let plan = json(&structured);
    assert!(plan.get("diff").is_none());
    assert!(!String::from_utf8_lossy(&structured.stdout).contains("diff --git"));

    let rendered = run(&repo, &["upgrade", "plan", "--repo", ".", "--diff"]);
    assert!(
        rendered.status.success(),
        "{}",
        String::from_utf8_lossy(&rendered.stderr)
    );
    let text = String::from_utf8(rendered.stdout).unwrap();
    let plan_digest = plan["plan_digest"].as_str().unwrap();
    assert!(text.contains(&format!("Plan SHA-256: {plan_digest}")));
    assert!(text.contains("escaped bytes shown from"));
    assert!(text.contains(&format!(
        "SHA-256 (raw) {}",
        plan["diff_sha256"].as_str().unwrap()
    )));
    assert!(text.contains("diff --git a/"));
    assert!(!text.contains(repo.to_string_lossy().as_ref()));
    let patch = text.split_once("Migration diff:\n").unwrap().1;
    assert_eq!(
        format!("{:x}", Sha256::digest(patch.as_bytes())),
        plan["diff_sha256"]
    );
    assert_eq!(git_status(&repo), "");

    let mixed = run(&repo, &["upgrade", "plan", "--diff", "--json"]);
    assert!(!mixed.status.success());
    assert!(
        String::from_utf8_lossy(&mixed.stderr)
            .contains("--diff and --json are separate review formats")
    );
}

#[test]
fn active_session_contract_is_digest_bound_without_sensitive_context() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let without_session = json(&run(&repo, &["upgrade", "plan", "--json"]));

    let session_id = register_version_pinned_session(&repo, "0.2.1");
    BrokerStore::open_in_repo(&repo)
        .unwrap()
        .claim_lease(session_id, "AGENTS.md", None)
        .unwrap();
    let with_session_output = run(&repo, &["upgrade", "plan", "--json"]);
    let with_session = json(&with_session_output);
    assert_ne!(with_session["plan_digest"], without_session["plan_digest"]);
    assert_eq!(
        with_session["repository_head"],
        without_session["repository_head"]
    );
    assert_eq!(
        with_session["existing_managed_state_digest"],
        without_session["existing_managed_state_digest"]
    );
    let active = with_session["active_sessions"].as_array().unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0]["session_id"], session_id);
    assert_eq!(active[0]["repository_schema"], Value::Null);
    assert_eq!(active[0]["aethyme_version"], "0.2.1");
    assert_eq!(with_session["safe"], false);
    assert_eq!(with_session["shared_policy_or_gate_migration"], true);
    assert!(
        with_session["blockers"][0]
            .as_str()
            .unwrap()
            .contains("sessions are active")
    );
    assert_eq!(with_session["relevant_leases"][0]["session_id"], session_id);
    assert_eq!(with_session["relevant_leases"][0]["path"], "AGENTS.md");
    let serialized = String::from_utf8(with_session_output.stdout).unwrap();
    assert!(!serialized.contains("session accepted before Homebrew update"));
    assert!(!serialized.contains(repo.to_string_lossy().as_ref()));
}

#[test]
fn migration_diff_never_enters_reports_events_or_metrics() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let reviewed = run(&repo, &["upgrade", "plan", "--diff"]);
    assert!(reviewed.status.success());
    assert!(String::from_utf8_lossy(&reviewed.stdout).contains("diff --git a/"));

    for args in [
        &[
            "broker",
            "advanced",
            "report",
            "capture",
            "--kind",
            "bug",
            "--title",
            "upgrade privacy",
            "--stdout",
        ][..],
        &["broker", "advanced", "metrics", "--json"][..],
        &["broker", "advanced", "events", "--json"][..],
    ] {
        let output = run(&repo, args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let rendered = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!rendered.contains("diff --git a/"), "{args:?}: {rendered}");
        assert!(
            !rendered.contains("Migration diff:"),
            "{args:?}: {rendered}"
        );
    }
}

#[test]
fn plan_uses_committed_head_and_apply_preserves_disjoint_dirty_work() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let clean_plan = json(&run(&repo, &["upgrade", "plan", "--json"]));
    fs::write(repo.join("README.md"), "locally edited\n").unwrap();
    fs::write(repo.join("package.json"), r#"{"scripts":{"test":"false"}}"#).unwrap();
    fs::write(repo.join("notes\nrésumé.txt"), "unicode and newline path\n").unwrap();
    fs::write(
        repo.join(".aethyme/broker.db-incidental"),
        "ignored and incidental\n",
    )
    .unwrap();

    let plan = json(&run(&repo, &["upgrade", "plan", "--json"]));
    assert_eq!(plan["safe"], true);
    assert_ne!(plan["plan_digest"], clean_plan["plan_digest"]);
    assert_eq!(plan["changes"], clean_plan["changes"]);
    assert_eq!(plan["examined_paths"], clean_plan["examined_paths"]);
    assert!(
        plan["overlapping_dirty_paths"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        plan["dirty_paths"],
        serde_json::json!(["README.md", "notes\nrésumé.txt", "package.json"])
    );
    assert_eq!(plan["disjoint_dirty_paths"], plan["dirty_paths"]);
    assert!(
        plan["warnings"][0]
            .as_str()
            .unwrap()
            .contains("were not inputs")
    );
    assert!(
        plan["examined_paths"]
            .as_array()
            .unwrap()
            .iter()
            .all(|path| path != "package.json" && path != ".aethyme/broker.db-incidental")
    );

    let digest = plan["plan_digest"].as_str().unwrap();
    let applied = json(&run(
        &repo,
        &["upgrade", "apply", "--confirm", digest, "--json"],
    ));
    assert_eq!(applied["applied"], true);
    assert_eq!(
        fs::read_to_string(repo.join("README.md")).unwrap(),
        "locally edited\n"
    );
    assert_eq!(
        fs::read_to_string(repo.join("package.json")).unwrap(),
        r#"{"scripts":{"test":"false"}}"#
    );
    assert_eq!(
        fs::read_to_string(repo.join("notes\nrésumé.txt")).unwrap(),
        "unicode and newline path\n"
    );
}

#[test]
fn overlapping_dirty_paths_block_without_recommending_stash() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    fs::write(repo.join("AGENTS.md"), "locally customized policy\n").unwrap();

    let plan = json(&run(&repo, &["upgrade", "plan", "--json"]));
    assert_eq!(plan["safe"], false);
    assert!(
        plan["dirty_paths"]
            .as_array()
            .unwrap()
            .iter()
            .any(|path| path == "AGENTS.md")
    );
    assert!(
        plan["overlapping_dirty_paths"]
            .as_array()
            .unwrap()
            .iter()
            .any(|path| path == "AGENTS.md")
    );
    assert!(plan["disjoint_dirty_paths"].as_array().unwrap().is_empty());
    let rendered = serde_json::to_string(&plan).unwrap();
    assert!(rendered.contains("managed Aethyme pre-commit lane"));
    assert!(!rendered.contains("stash"));
    assert!(!repo.join(".aethyme/repository.json").exists());
}

#[test]
fn dirty_path_report_includes_both_sides_of_a_staged_rename() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    fs::write(repo.join("original.txt"), "tracked\n").unwrap();
    commit_all(&repo, "add rename source");
    git(&repo, &["mv", "original.txt", "renamed.txt"]);

    let plan = json(&run(&repo, &["upgrade", "plan", "--json"]));
    assert_eq!(
        plan["dirty_paths"],
        serde_json::json!(["original.txt", "renamed.txt"])
    );
    assert_eq!(plan["disjoint_dirty_paths"], plan["dirty_paths"]);
    assert!(
        plan["overlapping_dirty_paths"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn active_worktree_content_cannot_invent_canonical_enrollment() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    fs::write(
        repo.join("AGENTS.md"),
        "# Incidental local edit\n\n## Broker Coordination\n",
    )
    .unwrap();

    let result = run(&repo, &["upgrade", "plan", "--json"]);
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("repository is not enrolled"),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[cfg(unix)]
#[test]
fn homebrew_upgrade_mid_session_preserves_commit_and_recovery_lanes() {
    let temp = tmp_dir();
    let repo = repository(temp.path());

    // The optional settings file is machine-local and the CLI subprocess uses
    // an isolated XDG config directory. Give this fixture a repo-local exclude
    // so its status is independent of the test runner's global Git ignores.
    let exclude_path = repo.join(".git/info/exclude");
    let mut exclude = fs::read_to_string(&exclude_path).unwrap();
    if !exclude
        .lines()
        .any(|line| line.trim() == "/.claude/settings.local.json")
    {
        if !exclude.ends_with('\n') {
            exclude.push('\n');
        }
        exclude.push_str("/.claude/settings.local.json\n");
        fs::write(&exclude_path, exclude).unwrap();
    }

    old_canonical_deployment(&repo);
    let local_settings = repo.join(".claude/settings.local.json");
    assert!(local_settings.is_file());
    let empty_git_config = temp.path().join("empty-git-config");
    fs::write(&empty_git_config, "").unwrap();
    let ignored = git_command(&repo)
        .args(["check-ignore", "-v", "--", ".claude/settings.local.json"])
        .env("XDG_CONFIG_HOME", repo.join("empty-config"))
        .env("GIT_CONFIG_GLOBAL", &empty_git_config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        ignored.status.success(),
        "repo-local exclude must ignore the generated machine-local settings file under controlled Git config: {}",
        String::from_utf8_lossy(&ignored.stderr)
    );
    assert!(
        String::from_utf8_lossy(&ignored.stdout).contains(".git/info/exclude"),
        "the exclusion must come from this fixture's repository-local exclude: {}",
        String::from_utf8_lossy(&ignored.stdout)
    );

    let session = register_version_pinned_session(&repo, "0.2.1");
    let session_arg = session.to_string();

    // 09:51 — the previously installed binary and managed hook accept work.
    let installed_binary = temp.path().join("homebrew/bin/aethyme");
    fs::create_dir_all(installed_binary.parent().unwrap()).unwrap();
    write_executable(&installed_binary, "#!/bin/sh\nexit 0\n");
    hooks::install(&GitRepo::discover(&repo).unwrap(), &installed_binary).unwrap();
    fs::write(repo.join("before-update.txt"), "accepted before update\n").unwrap();
    git(&repo, &["add", "before-update.txt"]);
    assert!(
        git_commit(&repo, "commit before Homebrew update")
            .status
            .success()
    );

    // 09:58 — Homebrew replaces the executable at the same path with the
    // schema-1 binary while the accepted schema-0 session remains active.
    write_executable(
        &installed_binary,
        &format!("#!/bin/sh\nexec \"{}\" \"$@\"\n", aethyme_bin().display()),
    );
    fs::write(
        repo.join("mid-session-wip.txt"),
        "must remain committable\n",
    )
    .unwrap();
    git(&repo, &["add", "mid-session-wip.txt"]);

    let upgrade_plan = json(&run(&repo, &["upgrade", "plan", "--json"]));
    assert_eq!(upgrade_plan["safe"], false);
    assert_eq!(
        upgrade_plan["dirty_paths"],
        serde_json::json!(["mid-session-wip.txt"])
    );
    assert!(
        upgrade_plan["blockers"][0]
            .as_str()
            .unwrap()
            .contains("sessions are active"),
        "unexpected upgrade plan: {upgrade_plan:#}"
    );
    assert!(
        upgrade_plan["disjoint_dirty_paths"]
            .as_array()
            .unwrap()
            .iter()
            .any(|path| path == "mid-session-wip.txt")
    );
    assert!(
        upgrade_plan["examined_paths"]
            .as_array()
            .unwrap()
            .iter()
            .all(|path| path != "mid-session-wip.txt")
    );

    // 10:11 — diagnostic and coordinated recovery surfaces remain reachable
    // while the new binary sees the old repository deployment.
    for args in [
        &["broker", "status", "--full", "--json"][..],
        &["broker", "advanced", "leases", "--json"][..],
        &["broker", "advanced", "operations", "--json"][..],
        &[
            "broker",
            "advanced",
            "git",
            "--session",
            &session_arg,
            "--",
            "status",
            "--short",
        ][..],
    ] {
        let output = run(&repo, args);
        assert!(
            output.status.success(),
            "recovery lane {args:?} was frozen: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let report_filing = run(
        &repo,
        &[
            "broker",
            "advanced",
            "report",
            "file",
            "missing.issue.md",
            "--repo",
            "owner/repo",
            "--confirm",
            &"a".repeat(64),
        ],
    );
    assert!(!report_filing.status.success());
    assert!(!String::from_utf8_lossy(&report_filing.stderr).contains("embedded upgrade"));

    // No --no-verify escape hatch: the updated binary honors the pinned
    // session contract through the ordinary managed pre-commit lane.
    let committed = git_commit(&repo, "commit after Homebrew update");
    assert!(
        committed.status.success(),
        "updated binary stranded the session: {}",
        String::from_utf8_lossy(&committed.stderr)
    );

    for args in [
        &[
            "broker",
            "start",
            "--task",
            "must stay blocked",
            "--short-name",
            "Blocked",
        ][..],
        &["broker", "advanced", "issues", "upsert"][..],
    ] {
        let blocked = run(&repo, args);
        assert!(
            !blocked.status.success(),
            "incompatible mutation ran: {args:?}"
        );
        let stderr = String::from_utf8_lossy(&blocked.stderr);
        assert!(stderr.contains("broker command refused"), "{stderr}");
        assert!(stderr.contains("managed pre-commit lane"), "{stderr}");
        assert!(!stderr.contains("stash"), "{stderr}");
    }

    let finish_output = run(
        &repo,
        &["broker", "finish", "--session", &session_arg, "--json"],
    );
    assert_eq!(finish_output.status.code(), Some(3));
    let finish: serde_json::Value = serde_json::from_slice(&finish_output.stdout).unwrap();
    assert_eq!(finish["status"], "blocked");
    assert_eq!(finish["error"]["code"], 3);
    assert!(
        finish["error"]["message"]
            .as_str()
            .is_some_and(|message| !message.is_empty())
    );
    assert!(
        finish["recommended_next_action"]
            .as_str()
            .is_some_and(|action| !action.is_empty()),
        "{finish:#}"
    );
}

#[test]
fn canonical_local_only_refusal_remains_exact() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);

    let refused = run(&repo, &["upgrade", "plan", "--local-only"]);
    assert!(!refused.status.success());
    assert_eq!(
        String::from_utf8_lossy(&refused.stderr),
        "aethyme upgrade: repository is enrolled as Canonical, not LocalOnly\n"
    );
}

#[test]
fn newer_repository_names_coordinated_operation_refusals() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    fs::write(
        repo.join(".aethyme/repository.json"),
        serde_json::to_vec(&serde_json::json!({
            "schema_version": 2,
            "applied_migrations": ["repository-deployment-v1"]
        }))
        .unwrap(),
    )
    .unwrap();

    let refused = run(
        &repo,
        &[
            "broker",
            "advanced",
            "gh",
            "--session",
            "1",
            "--repo",
            "owner/repo",
            "--",
            "issue",
            "list",
        ],
    );
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("coordinated operation refused"), "{stderr}");
    assert!(
        stderr.contains("update Aethyme before retrying the coordinated operation"),
        "{stderr}"
    );
}

#[test]
fn obsolete_repository_status_is_a_genuinely_non_mutating_snapshot() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let session = adopt_legacy_session(&repo);
    fs::write(repo.join("legacy-wip.txt"), "not leased by a snapshot\n").unwrap();

    let before_store = BrokerStore::open_in_repo(&repo).unwrap();
    let before_events = before_store.events_after(0, 10_000).unwrap();
    let before_leases = before_store.active_leases().unwrap();
    drop(before_store);
    let metrics_path = repo.join(".aethyme/logs/command-metrics.jsonl");
    let before_metrics = fs::read(&metrics_path).ok();

    let status = run(&repo, &["broker", "status", "--full", "--json"]);
    let report = json(&status);
    assert!(report["agents"].as_array().unwrap().iter().any(|agent| {
        agent["id"] == session && agent["repository_contract"]["repository_schema"].is_null()
    }));

    let after_store = BrokerStore::open_in_repo(&repo).unwrap();
    assert_eq!(
        serde_json::to_value(after_store.events_after(0, 10_000).unwrap()).unwrap(),
        serde_json::to_value(before_events).unwrap()
    );
    assert_eq!(
        serde_json::to_value(after_store.active_leases().unwrap()).unwrap(),
        serde_json::to_value(before_leases).unwrap()
    );
    assert_eq!(fs::read(&metrics_path).ok(), before_metrics);
}

/// `status --refresh` writes, so a read-only snapshot refuses it; the refusal
/// must say why the repository is read-only for this binary and what to run
/// next, not only that the mode exists (SP42, 2026-10-03).
#[test]
fn read_only_refresh_refusal_names_the_cause_and_the_next_action() {
    let newer = aethyme_broker::REPOSITORY_SCHEMA_VERSION + 1;
    let cases = [
        (
            None,
            vec![
                "requires an embedded upgrade",
                "upgrade required: repository deployment schema 0",
                "aethyme upgrade plan --repo .",
            ],
        ),
        (
            Some(serde_json::json!({
                "schema_version": newer,
                "applied_migrations": ["repository-deployment-v1"]
            })),
            vec![
                "newer than this binary supports",
                "update Aethyme before retrying the broker command",
            ],
        ),
    ];
    for (marker, expected) in cases {
        let temp = tmp_dir();
        let repo = repository(temp.path());
        old_canonical_deployment(&repo);
        if let Some(marker) = marker {
            fs::write(
                repo.join(".aethyme/repository.json"),
                serde_json::to_vec(&marker).unwrap(),
            )
            .unwrap();
        }

        let refused = run(&repo, &["broker", "status", "--refresh"]);
        assert!(!refused.status.success());
        let stderr = String::from_utf8_lossy(&refused.stderr);
        let binary = format!("aethyme {} uses schema", env!("CARGO_PKG_VERSION"));
        let common = [
            "`--refresh` writes broker state",
            "read-only compatibility snapshot",
            binary.as_str(),
            "run `aethyme broker status` without --refresh",
        ];
        for needle in expected.iter().chain(common.iter()) {
            assert!(stderr.contains(needle), "missing {needle:?} in: {stderr}");
        }

        let snapshot = run(&repo, &["broker", "status", "--full", "--json"]);
        assert!(
            snapshot.status.success(),
            "the suggested alternative must work: {}",
            String::from_utf8_lossy(&snapshot.stderr)
        );
    }
}

#[test]
fn older_repository_allows_diagnostics_recovery_and_only_pinned_continuation() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let session = adopt_legacy_session(&repo);

    for args in [
        &["broker", "status", "--full", "--json"][..],
        &["broker", "advanced", "agents", "--json"][..],
        &["broker", "advanced", "leases", "--json"][..],
        &["broker", "advanced", "operations", "--json"][..],
        &["broker", "advanced", "events", "--json"][..],
        &["broker", "advanced", "report", "list", "--json"][..],
        &[
            "broker",
            "advanced",
            "report",
            "capture",
            "--kind",
            "bug",
            "--title",
            "legacy diagnostics",
            "--stdout",
        ][..],
    ] {
        let output = run(&repo, args);
        assert!(
            output.status.success(),
            "diagnostic command failed: {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let session_arg = session.to_string();
    let continued = run(
        &repo,
        &[
            "broker",
            "advanced",
            "exec",
            "--session",
            &session_arg,
            "--",
            "true",
        ],
    );
    assert!(
        continued.status.success(),
        "{}",
        String::from_utf8_lossy(&continued.stderr)
    );
    let coordinated_git = run(
        &repo,
        &[
            "broker",
            "advanced",
            "git",
            "--session",
            &session_arg,
            "--",
            "status",
            "--short",
        ],
    );
    assert!(
        coordinated_git.status.success(),
        "{}",
        String::from_utf8_lossy(&coordinated_git.stderr)
    );

    let finished = run(
        &repo,
        &["broker", "finish", "--session", &session_arg, "--json"],
    );
    assert!(
        finished.status.success(),
        "{}",
        String::from_utf8_lossy(&finished.stderr)
    );
    let handoff = run(
        &repo,
        &[
            "broker",
            "advanced",
            "handoff",
            "--session",
            &session_arg,
            "--json",
        ],
    );
    assert!(
        handoff.status.success(),
        "{}",
        String::from_utf8_lossy(&handoff.stderr)
    );

    for args in [
        &["broker", "submit", "--session", "9999"][..],
        &["broker", "start", "--task", "work", "--short-name", "Work"][..],
        &[
            "broker",
            "start",
            "--reuse",
            "--task",
            "work",
            "--short-name",
            "Work",
        ][..],
        &["broker", "advanced", "issues", "upsert"][..],
    ] {
        let output = run(&repo, args);
        assert!(!output.status.success(), "broker command ran: {args:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("repository deployment requires an embedded upgrade"),
            "unexpected refusal for {args:?}: {stderr}"
        );
    }

    let upgrade = run(&repo, &["upgrade", "plan", "--json"]);
    assert!(
        upgrade.status.success(),
        "{}",
        String::from_utf8_lossy(&upgrade.stderr)
    );
}

#[test]
fn managed_pre_commit_allows_an_accepted_session_pinned_to_the_old_contract() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let session = adopt_legacy_session(&repo);
    let stored = BrokerStore::open_in_repo(&repo)
        .unwrap()
        .session(session)
        .unwrap();
    assert_eq!(
        stored
            .repository_contract
            .as_ref()
            .and_then(|contract| contract.repository_schema),
        None,
        "the accepted session remains pinned to schema 0"
    );

    let checkout = GitRepo::discover(&repo).unwrap();
    hooks::install(&checkout, &aethyme_bin()).unwrap();
    fs::write(repo.join("accepted-wip.txt"), "preserved across update\n").unwrap();
    git(&repo, &["add", "accepted-wip.txt"]);

    let committed = git_commit(&repo, "commit accepted legacy work");
    assert!(
        committed.status.success(),
        "accepted pinned session was stranded:\n{}",
        String::from_utf8_lossy(&committed.stderr)
    );
    assert_eq!(git_status(&repo), "");
}

#[test]
fn managed_pre_commit_refuses_without_an_eligible_session_and_preserves_work() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let session = adopt_legacy_session(&repo);
    let mut store = BrokerStore::open_in_repo(&repo).unwrap();
    store
        .set_session_status(session, SessionStatus::Exited, None)
        .unwrap();

    let checkout = GitRepo::discover(&repo).unwrap();
    hooks::install(&checkout, &aethyme_bin()).unwrap();
    fs::write(repo.join("retained-wip.txt"), "must remain staged\n").unwrap();
    git(&repo, &["add", "retained-wip.txt"]);
    let head_before = git_stdout(&repo, &["rev-parse", "HEAD"]);

    let refused = git_commit(&repo, "must be refused");
    assert!(!refused.status.success());
    assert_eq!(
        String::from_utf8_lossy(&refused.stderr),
        "git commit refused by Aethyme pre-commit:\n\
         repository deployment schema 0 must be upgraded to schema 1.\n\
         Your changes remain in the worktree.\n"
    );
    assert_eq!(git_stdout(&repo, &["rev-parse", "HEAD"]), head_before);
    assert_eq!(
        fs::read_to_string(repo.join("retained-wip.txt")).unwrap(),
        "must remain staged\n"
    );
    assert!(git_status(&repo).contains("A  retained-wip.txt"));
}

#[test]
fn repository_compatibility_states_preserve_refusal_remediation() {
    let cases = [
        (
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 2,
                "applied_migrations": ["repository-deployment-v1"]
            }))
            .unwrap(),
            "newer than this binary supports",
            false,
        ),
        (
            b"{not-json\n".to_vec(),
            "deployment marker is invalid",
            false,
        ),
        (
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 0,
                "applied_migrations": ["repository-deployment-v1:in-progress"]
            }))
            .unwrap(),
            "repository deployment requires an embedded upgrade",
            true,
        ),
    ];

    for (marker, expected, recovery_allowed) in cases {
        let temp = tmp_dir();
        let repo = repository(temp.path());
        old_canonical_deployment(&repo);
        fs::write(repo.join(".aethyme/repository.json"), marker).unwrap();

        let diagnostic = run(&repo, &["broker", "status", "--full", "--json"]);
        assert!(
            diagnostic.status.success(),
            "read-only diagnostics must survive {expected}: {}",
            String::from_utf8_lossy(&diagnostic.stderr)
        );

        let mutation = run(
            &repo,
            &[
                "broker",
                "start",
                "--task",
                "blocked",
                "--short-name",
                "Blocked",
            ],
        );
        assert!(!mutation.status.success());
        let stderr = String::from_utf8_lossy(&mutation.stderr);
        assert!(stderr.contains(expected), "expected {expected:?}: {stderr}");

        let recovery = run(&repo, &["broker", "finish", "close", "--session", "9999"]);
        let recovery_stderr = String::from_utf8_lossy(&recovery.stderr);
        assert!(!recovery.status.success());
        assert_eq!(
            recovery_stderr.contains(expected),
            !recovery_allowed,
            "unexpected recovery routing for {expected}: {recovery_stderr}"
        );

        let upgrade = run(&repo, &["upgrade", "plan", "--json"]);
        assert!(
            upgrade.status.success(),
            "upgrade capability was blocked before dispatch: {}",
            String::from_utf8_lossy(&upgrade.stderr)
        );
    }
}

#[cfg(unix)]
#[test]
fn plan_refuses_managed_paths_that_escape_through_symlinks() {
    use std::os::unix::fs::symlink;

    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    fs::remove_dir_all(repo.join(".codex")).unwrap();
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, repo.join(".codex")).unwrap();
    commit_all(&repo, "replace managed directory with a symlink");

    let plan = json(&run(&repo, &["upgrade", "plan", "--json"]));
    assert_eq!(plan["safe"], false);
    assert!(plan["blockers"].as_array().unwrap().iter().any(|blocker| {
        blocker
            .as_str()
            .unwrap()
            .contains("never write through symlinks")
    }));
    assert!(plan["changes"].as_array().unwrap().iter().any(|change| {
        change["path"] == ".codex/skills/aethyme/SKILL.md" && change["requires_resolution"] == true
    }));
    assert!(fs::read_dir(&outside).unwrap().next().is_none());
}

#[test]
fn local_only_upgrade_stays_untracked_and_does_not_follow_the_clone() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    let bridge = run(
        &repo,
        &["deploy", "bridge", "--repo", repo.to_str().unwrap()],
    );
    assert!(bridge.status.success());
    commit_all(&repo, "add local activation bridge");
    let deployed = run(
        &repo,
        &["deploy", "--local-only", "--repo", repo.to_str().unwrap()],
    );
    assert!(deployed.status.success());
    fs::remove_file(repo.join(".aethyme/local/repository.json")).unwrap();
    assert_eq!(git_status(&repo), "");

    let plan = json(&run(&repo, &["upgrade", "plan", "--local-only", "--json"]));
    let digest = plan["plan_digest"].as_str().unwrap();
    let applied = run(
        &repo,
        &[
            "upgrade",
            "apply",
            "--local-only",
            "--confirm",
            digest,
            "--json",
        ],
    );
    assert_eq!(json(&applied)["applied"], true);
    assert!(repo.join(".aethyme/local/repository.json").is_file());
    assert_eq!(git_status(&repo), "");
}

#[cfg(unix)]
#[test]
fn interrupted_upgrades_recover_every_transaction_boundary() {
    for crash_point in [
        "after_journal",
        "after_first_replacement",
        "after_replacements",
        "after_marker",
    ] {
        let temp = tmp_dir();
        let repo = repository(temp.path());
        old_canonical_deployment(&repo);
        let plan = json(&run(&repo, &["upgrade", "plan", "--json"]));
        let digest = plan["plan_digest"].as_str().unwrap();

        let crashed = command(&repo)
            .env("AETHYME_TEST_UPGRADE_CRASH", crash_point)
            .args(["upgrade", "apply", "--confirm", digest, "--json"])
            .output()
            .unwrap();
        assert_eq!(
            crashed.status.code(),
            Some(86),
            "crash seam {crash_point} did not terminate at the requested boundary: {}",
            String::from_utf8_lossy(&crashed.stderr)
        );

        let recovered = json(&run(
            &repo,
            &["upgrade", "recover", "--plan", digest, "--json"],
        ));
        assert_eq!(recovered["schema_version"], 1);
        assert_eq!(recovered["plan_digest"], digest);
        assert_eq!(recovered["recovered"], true);
        assert!(!recovered["restored_paths"].as_array().unwrap().is_empty());
        assert_eq!(git_status(&repo), "", "failed after {crash_point}");

        let replanned = json(&run(&repo, &["upgrade", "plan", "--json"]));
        assert_eq!(replanned["plan_digest"], plan["plan_digest"]);
        assert_eq!(replanned["safe"], plan["safe"]);
        assert_eq!(replanned["planned_paths"], plan["planned_paths"]);
        assert_eq!(replanned["changes"], plan["changes"]);

        let repeated = run(&repo, &["upgrade", "recover", "--plan", digest, "--json"]);
        assert!(!repeated.status.success());
        assert!(
            String::from_utf8_lossy(&repeated.stderr)
                .contains("an in-progress marker alone never authorizes retry")
        );
    }
}

#[cfg(unix)]
#[test]
fn recovery_refuses_unknown_worktree_edits_after_a_crash() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let plan = json(&run(&repo, &["upgrade", "plan", "--json"]));
    let digest = plan["plan_digest"].as_str().unwrap();

    let crashed = command(&repo)
        .env("AETHYME_TEST_UPGRADE_CRASH", "after_replacements")
        .args(["upgrade", "apply", "--confirm", digest])
        .output()
        .unwrap();
    assert_eq!(crashed.status.code(), Some(86));
    fs::write(
        repo.join("AGENTS.md"),
        "edited after the interrupted upgrade\n",
    )
    .unwrap();

    let recovery = run(&repo, &["upgrade", "recover", "--plan", digest]);
    assert!(!recovery.status.success());
    assert!(
        String::from_utf8_lossy(&recovery.stderr)
            .contains("AGENTS.md changed after the interrupted upgrade")
    );
    assert_eq!(
        fs::read_to_string(repo.join("AGENTS.md")).unwrap(),
        "edited after the interrupted upgrade\n"
    );
}

#[cfg(unix)]
#[test]
fn interrupted_recovery_resumes_the_same_rollback() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let plan = json(&run(&repo, &["upgrade", "plan", "--json"]));
    let digest = plan["plan_digest"].as_str().unwrap();

    let apply = command(&repo)
        .env("AETHYME_TEST_UPGRADE_CRASH", "after_marker")
        .args(["upgrade", "apply", "--confirm", digest])
        .output()
        .unwrap();
    assert_eq!(apply.status.code(), Some(86));
    let recovery = command(&repo)
        .env("AETHYME_TEST_UPGRADE_CRASH", "after_first_recovery_restore")
        .args(["upgrade", "recover", "--plan", digest])
        .output()
        .unwrap();
    assert_eq!(recovery.status.code(), Some(86));

    let resumed = json(&run(
        &repo,
        &["upgrade", "recover", "--plan", digest, "--json"],
    ));
    assert_eq!(resumed["recovered"], true);
    assert_eq!(git_status(&repo), "");
    assert_eq!(
        json(&run(&repo, &["upgrade", "plan", "--json"]))["plan_digest"],
        plan["plan_digest"]
    );
}

#[cfg(unix)]
#[test]
fn recovery_refuses_repository_head_movement_after_a_crash() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let plan = json(&run(&repo, &["upgrade", "plan", "--json"]));
    let digest = plan["plan_digest"].as_str().unwrap();
    let crashed = command(&repo)
        .env("AETHYME_TEST_UPGRADE_CRASH", "after_journal")
        .args(["upgrade", "apply", "--confirm", digest])
        .output()
        .unwrap();
    assert_eq!(crashed.status.code(), Some(86));

    fs::write(repo.join("later.txt"), "committed after interruption\n").unwrap();
    git(&repo, &["add", "later.txt"]);
    git(
        &repo,
        &[
            "-c",
            "user.name=Aethyme Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "--no-verify",
            "-m",
            "record later work",
        ],
    );

    let recovery = run(&repo, &["upgrade", "recover", "--plan", digest]);
    assert!(!recovery.status.success());
    assert!(String::from_utf8_lossy(&recovery.stderr).contains("HEAD moved"));
    assert_eq!(
        fs::read_to_string(repo.join("later.txt")).unwrap(),
        "committed after interruption\n"
    );
}

#[test]
fn an_unjournaled_in_progress_marker_never_authorizes_retry() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let plan = json(&run(&repo, &["upgrade", "plan", "--json"]));
    let digest = plan["plan_digest"].as_str().unwrap();
    fs::write(
        repo.join(".aethyme/repository.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": 0,
            "applied_migrations": ["repository-deployment-v1:in-progress"]
        }))
        .unwrap(),
    )
    .unwrap();

    let apply = run(&repo, &["upgrade", "apply", "--confirm", digest]);
    assert!(!apply.status.success());
    assert!(
        String::from_utf8_lossy(&apply.stderr)
            .contains("an in-progress marker never authorizes retry")
    );

    let recover = run(&repo, &["upgrade", "recover", "--plan", digest]);
    assert!(!recover.status.success());
    assert!(
        String::from_utf8_lossy(&recover.stderr)
            .contains("an in-progress marker alone never authorizes retry")
    );
}

#[test]
fn apply_revalidates_head_dirty_state_and_live_sessions_before_journaling() {
    let head_temp = tmp_dir();
    let head_repo = repository(head_temp.path());
    old_canonical_deployment(&head_repo);
    let head_plan = json(&run(&head_repo, &["upgrade", "plan", "--json"]));
    let head_digest = head_plan["plan_digest"].as_str().unwrap();
    fs::write(head_repo.join("later.txt"), "committed after review\n").unwrap();
    commit_all(&head_repo, "move head after upgrade review");
    let moved = run(&head_repo, &["upgrade", "apply", "--confirm", head_digest]);
    assert!(!moved.status.success());
    assert!(String::from_utf8_lossy(&moved.stderr).contains("changed after review"));
    assert!(!head_repo.join(".aethyme/repository.json").exists());

    let dirty_temp = tmp_dir();
    let dirty_repo = repository(dirty_temp.path());
    old_canonical_deployment(&dirty_repo);
    let dirty_plan = json(&run(&dirty_repo, &["upgrade", "plan", "--json"]));
    let dirty_digest = dirty_plan["plan_digest"].as_str().unwrap();
    fs::write(dirty_repo.join("notes.txt"), "disjoint but added later\n").unwrap();
    let dirtied = run(
        &dirty_repo,
        &["upgrade", "apply", "--confirm", dirty_digest],
    );
    assert!(!dirtied.status.success());
    assert!(String::from_utf8_lossy(&dirtied.stderr).contains("changed after review"));
    assert_eq!(
        fs::read_to_string(dirty_repo.join("notes.txt")).unwrap(),
        "disjoint but added later\n"
    );

    let session_temp = tmp_dir();
    let session_repo = repository(session_temp.path());
    old_canonical_deployment(&session_repo);
    let session_plan = json(&run(&session_repo, &["upgrade", "plan", "--json"]));
    let session_digest = session_plan["plan_digest"].as_str().unwrap();
    let _session = adopt_legacy_session(&session_repo);
    let active = run(
        &session_repo,
        &["upgrade", "apply", "--confirm", session_digest],
    );
    assert!(!active.status.success());
    assert!(String::from_utf8_lossy(&active.stderr).contains("sessions are active"));
    assert!(!session_repo.join(".aethyme/repository.json").exists());
}

#[test]
fn reviewed_migration_diff_exactly_matches_the_applied_tree() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let planned = run(&repo, &["upgrade", "plan", "--diff"]);
    assert!(planned.status.success());
    let planned_text = String::from_utf8(planned.stdout).unwrap();
    let expected_diff = planned_text
        .split_once("Migration diff:\n")
        .expect("text plan must delimit its migration diff")
        .1;
    let plan = json(&run(&repo, &["upgrade", "plan", "--json"]));
    let digest = plan["plan_digest"].as_str().unwrap();
    assert!(
        run(&repo, &["upgrade", "apply", "--confirm", digest])
            .status
            .success()
    );

    let paths = plan["planned_paths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|path| path.as_str().unwrap())
        .collect::<Vec<_>>();
    let mut add_args = vec!["add", "-f", "--"];
    add_args.extend(paths.iter().copied());
    git(&repo, &add_args);
    let mut diff_args = vec![
        "diff",
        "--cached",
        "--binary",
        "--full-index",
        "--no-ext-diff",
        "--no-textconv",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "HEAD",
        "--",
    ];
    diff_args.extend(paths.iter().copied());
    let actual_diff = String::from_utf8(git(&repo, &diff_args).stdout).unwrap();
    assert_eq!(actual_diff, expected_diff);
}

fn git_status(repo: &Path) -> String {
    let output = git_command(repo)
        .args(["status", "--porcelain", "--untracked-files=all"])
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn git(repo: &Path, args: &[&str]) -> Output {
    let output = git_command(repo).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn git_stdout(repo: &Path, args: &[&str]) -> String {
    String::from_utf8_lossy(&git(repo, args).stdout)
        .trim()
        .to_string()
}

fn git_commit(repo: &Path, message: &str) -> Output {
    git_command(repo)
        .args([
            "-c",
            "user.name=Aethyme Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-m",
            message,
        ])
        .output()
        .unwrap()
}

#[cfg(unix)]
fn write_executable(path: &Path, contents: &str) {
    use std::os::unix::fs::PermissionsExt;

    fs::write(path, contents).unwrap();
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

fn refused(repo: &Path, args: &[&str], message: &str) {
    let output = run(repo, args);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{args:?}: {stderr}");
    assert!(stderr.contains(message), "{args:?}: {stderr}");
}

#[test]
fn malformed_upgrade_requests_are_refused_before_any_write() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let digest = "a".repeat(64);
    let cases: [(&[&str], &str); 14] = [
        (&["upgrade"], "expected plan, apply, or recover"),
        (&["upgrade", "plan", "--nope"], "unknown option --nope"),
        (&["upgrade", "plan", "--repo"], "--repo requires a path"),
        (
            &["upgrade", "apply", "--confirm"],
            "--confirm requires a digest",
        ),
        (
            &["upgrade", "plan", "--resolution-file"],
            "--resolution-file requires a path",
        ),
        (
            &["upgrade", "plan", "--diff", "--json"],
            "separate review formats",
        ),
        (
            &["upgrade", "apply", "--diff"],
            "--diff is available only for upgrade plan",
        ),
        (
            &["upgrade", "apply"],
            "apply requires --confirm <plan-sha256>",
        ),
        (&["upgrade", "destroy"], "unknown action destroy"),
        (
            &["upgrade", "recover", "--nope"],
            "unknown recover option --nope",
        ),
        (
            &["upgrade", "recover", "--plan"],
            "--plan requires a digest",
        ),
        (&["upgrade", "recover", "--repo"], "--repo requires a path"),
        (&["upgrade", "recover"], "recover requires --plan"),
        (
            &["upgrade", "recover", "--plan", "abc"],
            "full 64-character SHA-256",
        ),
    ];
    for (args, message) in cases {
        refused(&repo, args, message);
    }
    refused(
        &repo,
        &["upgrade", "recover", "--plan", &digest],
        "no rollback journal for plan",
    );
    let help = run(&repo, &["upgrade", "--help"]);
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("aethyme upgrade recover"));
    assert_eq!(git_status(&repo), "");
    assert!(!repo.join(".aethyme/repository.json").exists());
}

#[test]
fn unusable_resolution_files_are_refused_with_the_reason() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let root = temp.path();
    let plan_with = |path: &Path, message: &str| {
        refused(
            &repo,
            &[
                "upgrade",
                "plan",
                "--resolution-file",
                path.to_str().unwrap(),
            ],
            message,
        );
    };
    plan_with(&root.join("absent.json"), "read resolution file");
    plan_with(root, "must be a regular non-symlink file");
    let large = root.join("large.json");
    fs::write(&large, vec![b' '; 1024 * 1024 + 1]).unwrap();
    plan_with(&large, "exceeds the 1 MiB limit");
    let garbage = root.join("garbage.json");
    fs::write(&garbage, "not json").unwrap();
    plan_with(&garbage, "invalid upgrade resolution file");
    let future = root.join("future.json");
    fs::write(&future, r#"{"schema_version":99,"resolutions":{}}"#).unwrap();
    plan_with(&future, "unsupported upgrade resolution schema 99");
    let unresolved = write_resolutions(
        root,
        "unresolved.json",
        serde_json::json!({"AGENTS.md": "unresolved"}),
    );
    plan_with(&unresolved, "must choose preserve, merge, or replace");
    let unmanaged = write_resolutions(
        root,
        "unmanaged.json",
        serde_json::json!({"src/main.rs": "preserve"}),
    );
    plan_with(&unmanaged, "names unmanaged upgrade path src/main.rs");
    let unnecessary = write_resolutions(
        root,
        "unnecessary.json",
        serde_json::json!({"AGENTS.md": "replace"}),
    );
    plan_with(&unnecessary, "resolution for AGENTS.md is unnecessary");
}

/// The rollback journal of `digest`, wherever the worktree's state key put it.
fn journal_file(repo: &Path, digest: &str) -> PathBuf {
    let name = format!("{digest}.rollback.json");
    fs::read_dir(repo.join(".git/aethyme-upgrades"))
        .unwrap()
        .map(|entry| entry.unwrap().path().join(&name))
        .find(|path| path.is_file())
        .expect("rollback journal")
}

#[cfg(unix)]
#[test]
fn a_tampered_rollback_journal_never_touches_the_repository() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let plan = json(&run(&repo, &["upgrade", "plan", "--json"]));
    let digest = plan["plan_digest"].as_str().unwrap();
    let crashed = command(&repo)
        .env("AETHYME_TEST_UPGRADE_CRASH", "after_replacements")
        .args(["upgrade", "apply", "--confirm", digest])
        .output()
        .unwrap();
    assert_eq!(crashed.status.code(), Some(86));
    let path = journal_file(&repo, digest);
    let original = fs::read(&path).unwrap();
    let journal: Value = serde_json::from_slice(&original).unwrap();
    let interrupted = git_status(&repo);
    let updated = journal["entries"]
        .as_array()
        .unwrap()
        .iter()
        .position(|entry| !entry["before"].is_null())
        .expect("an updated file with a backup");
    let marker = journal["entries"]
        .as_array()
        .unwrap()
        .iter()
        .position(|entry| entry["path"] == journal["marker_path"])
        .expect("the marker entry");

    let tamper = |change: &dyn Fn(&mut Value), message: &str| {
        let mut tampered = journal.clone();
        change(&mut tampered);
        fs::write(&path, serde_json::to_vec(&tampered).unwrap()).unwrap();
        refused(&repo, &["upgrade", "recover", "--plan", digest], message);
        assert_eq!(git_status(&repo), interrupted, "{message}");
    };
    tamper(
        &|journal| journal["schema_version"] = 99.into(),
        "unsupported rollback journal schema 99",
    );
    tamper(
        &|journal| journal["plan_digest"] = "b".repeat(64).into(),
        "plan digest does not match --plan",
    );
    tamper(
        &|journal| journal["existing_managed_state_digest"] = "short".into(),
        "journaled managed state contains an invalid SHA-256",
    );
    tamper(
        &|journal| journal["marker_path"] = "elsewhere.json".into(),
        "marker path does not match its repository mode",
    );
    tamper(
        &|journal| journal["recovery_command"] = "rm -rf /".into(),
        "unsupported recovery command",
    );
    tamper(
        &|journal| journal["entries"] = serde_json::json!([]),
        "contains no repository changes",
    );
    tamper(
        &|journal| journal["entries"][0]["path"] = "../escape".into(),
        "invalid repository-relative upgrade path",
    );
    tamper(
        &|journal| {
            let first = journal["entries"][0].clone();
            journal["entries"].as_array_mut().unwrap().push(first);
        },
        "rollback journal repeats path",
    );
    tamper(
        &|journal| journal["entries"][updated]["before"]["sha256"] = "c".repeat(64).into(),
        "rollback backup hash mismatch",
    );
    tamper(
        &|journal| journal["entries"][updated]["before"]["file_mode"] = "120000".into(),
        "unsupported mode 120000",
    );
    tamper(
        &|journal| journal["entries"][updated]["after_sha256"] = "zz".into(),
        "reviewed output contains an invalid SHA-256",
    );
    tamper(
        &|journal| journal["entries"][updated]["after_mode"] = "100600".into(),
        "unsupported mode 100600",
    );
    tamper(
        &|journal| journal["entries"][updated]["replacement_path"] = "other".into(),
        "transaction paths are invalid",
    );
    tamper(
        &|journal| journal["entries"][updated]["action"] = "unchanged".into(),
        "transaction paths are invalid",
    );
    tamper(
        &|journal| journal["entries"][updated]["after_mode"] = Value::Null,
        "action and output disagree",
    );
    tamper(
        &|journal| {
            let entry = &mut journal["entries"][marker];
            let replacement = entry["replacement_path"].as_str().unwrap();
            let tombstone = replacement.replace(".replacement", ".removed");
            entry["action"] = "delete".into();
            entry["after_sha256"] = Value::Null;
            entry["tombstone_path"] = tombstone.into();
            entry["replacement_path"] = Value::Null;
        },
        "does not install the repository marker last",
    );

    fs::write(&path, "{").unwrap();
    refused(
        &repo,
        &["upgrade", "recover", "--plan", digest],
        "invalid rollback journal",
    );
    fs::remove_file(&path).unwrap();
    let elsewhere = temp.path().join("journal-copy");
    fs::write(&elsewhere, &original).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
    refused(
        &repo,
        &["upgrade", "recover", "--plan", digest],
        "must be a regular non-symlink file",
    );

    // The untouched journal still recovers, and says what it restored.
    fs::remove_file(&path).unwrap();
    fs::write(&path, &original).unwrap();
    let recovered = run(&repo, &["upgrade", "recover", "--plan", digest]);
    let stdout = String::from_utf8_lossy(&recovered.stdout);
    assert!(recovered.status.success());
    assert!(
        stdout.contains(&format!("Recovered plan: {digest}")),
        "{stdout}"
    );
    assert!(stdout.contains("  restored: "), "{stdout}");
    assert_eq!(git_status(&repo), "");
}

#[test]
fn a_human_plan_lists_what_blocks_it() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let agents = fs::read_to_string(repo.join("AGENTS.md")).unwrap();
    fs::write(repo.join("AGENTS.md"), format!("# Ours\n{agents}x\n")).unwrap();
    fs::write(repo.join("CLAUDE.md"), "# Entirely ours\n").unwrap();
    commit_all(&repo, "customize policy");
    let _session = adopt_legacy_session(&repo);
    fs::write(repo.join("notes.txt"), "uncommitted\n").unwrap();

    let planned = run(&repo, &["upgrade", "plan", "--diff"]);
    let stdout = String::from_utf8_lossy(&planned.stdout);
    assert!(
        planned.status.success(),
        "{}",
        String::from_utf8_lossy(&planned.stderr)
    );
    for expected in [
        "Repository schema: ",
        "Applied: false",
        "  migration: ",
        "  dirty path: notes.txt",
        "  disjoint dirty path: notes.txt",
        "  live session: ",
        "  blocker: customized policy CLAUDE.md",
        "  policy: CLAUDE.md",
        "Next: ",
        "Migration diff preview: ",
    ] {
        assert!(stdout.contains(expected), "missing {expected:?}: {stdout}");
    }
}

#[test]
fn customized_gates_and_broken_markers_name_the_choices_that_remain() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let gates = repo.join(".aethyme/gates.toml");
    let claude = "# ours\n<!-- AETHYME:BEGIN generated -->\nunterminated\n";
    fs::create_dir_all(gates.parent().unwrap()).unwrap();
    let blockers = |gates_text: &str, choice: &str| {
        fs::write(&gates, gates_text).unwrap();
        fs::write(repo.join("CLAUDE.md"), claude).unwrap();
        commit_all(&repo, "customize gates and policy");
        let resolutions = write_resolutions(
            temp.path(),
            "gates.json",
            serde_json::json!({".aethyme/gates.toml": choice, "CLAUDE.md": "merge"}),
        );
        let plan = json(&run(
            &repo,
            &[
                "upgrade",
                "plan",
                "--resolution-file",
                resolutions.to_str().unwrap(),
                "--json",
            ],
        ));
        plan["blockers"].to_string()
    };

    let invalid = blockers("this is [not toml\n", "merge");
    assert!(
        invalid
            .contains("cannot merge customized .aethyme/gates.toml: gates.toml is not valid TOML"),
        "{invalid}"
    );
    assert!(
        invalid.contains("cannot merge malformed managed markers in CLAUDE.md"),
        "{invalid}"
    );
    let future = blockers("schema = 9\n", "merge");
    assert!(future.contains("gates.toml schema must be"), "{future}");
    let replaced = blockers("this is [not toml\n", "replace");
    assert!(
        replaced.contains("cannot replace .aethyme/gates.toml because no supported manifest"),
        "{replaced}"
    );
}

#[test]
fn merged_gates_and_policy_keep_the_repository_text() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let gates =
        "# ours\n[[gate]]\nname = \"ours\"\ntriggers = [\"**\"]\ncommand = \"true\"\ncost = 1\n";
    fs::create_dir_all(repo.join(".aethyme")).unwrap();
    fs::write(repo.join(".aethyme/gates.toml"), gates).unwrap();
    fs::write(repo.join("CLAUDE.md"), "# Our rules\n").unwrap();
    commit_all(&repo, "customize gates and policy");
    let resolutions = write_resolutions(
        temp.path(),
        "merge.json",
        serde_json::json!({".aethyme/gates.toml": "merge", "CLAUDE.md": "merge"}),
    );
    let resolutions = resolutions.to_str().unwrap();
    let plan = json(&run(
        &repo,
        &[
            "upgrade",
            "plan",
            "--resolution-file",
            resolutions,
            "--json",
        ],
    ));
    assert_eq!(plan["safe"], true, "{plan}");
    let applied = run(
        &repo,
        &[
            "upgrade",
            "apply",
            "--resolution-file",
            resolutions,
            "--confirm",
            plan["plan_digest"].as_str().unwrap(),
        ],
    );
    let stdout = String::from_utf8_lossy(&applied.stdout);
    assert!(
        applied.status.success(),
        "{}",
        String::from_utf8_lossy(&applied.stderr)
    );
    assert!(stdout.contains("Applied: true"), "{stdout}");
    let migrated = fs::read_to_string(repo.join(".aethyme/gates.toml")).unwrap();
    assert!(migrated.contains("# ours"), "{migrated}");
    assert!(migrated.contains("schema = 1"), "{migrated}");
    let claude = fs::read_to_string(repo.join("CLAUDE.md")).unwrap();
    assert!(claude.starts_with("# Our rules\n"), "{claude}");
    assert!(
        claude.contains("<!-- AETHYME:BEGIN generated -->"),
        "{claude}"
    );
}

#[cfg(unix)]
#[test]
fn a_held_lock_an_unusable_state_path_and_leftover_artifacts_stop_apply() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let plan = json(&run(&repo, &["upgrade", "plan", "--json"]));
    let digest = plan["plan_digest"].as_str().unwrap();
    let apply = ["upgrade", "apply", "--confirm", digest];
    let state = repo.join(".git/aethyme-upgrades");

    fs::write(&state, "not a directory\n").unwrap();
    refused(&repo, &apply, "must be a directory");
    fs::remove_file(&state).unwrap();

    fs::create_dir_all(&state).unwrap();
    let lock = fs::File::create(state.join("upgrade.lock")).unwrap();
    lock.lock().unwrap();
    refused(&repo, &apply, "holds the exclusive upgrade lock");
    lock.unlock().unwrap();

    fs::write(repo.join(".git/info/exclude"), "*.aethyme-upgrade-*\n").unwrap();
    let paths = plan["planned_paths"].as_array().unwrap();
    let mut artifacts = Vec::new();
    for planned in paths {
        let planned = Path::new(planned.as_str().unwrap());
        let name = planned.file_name().unwrap().to_str().unwrap();
        for index in 0..paths.len() {
            let artifact = repo.join(planned).with_file_name(format!(
                ".{name}.aethyme-upgrade-{}-{index}.replacement",
                &digest[..12]
            ));
            if artifact.parent().unwrap().is_dir() {
                fs::write(&artifact, "leftover\n").unwrap();
                artifacts.push(artifact);
            }
        }
    }
    refused(&repo, &apply, "transaction artifact path");
    assert_eq!(git_status(&repo), "");
    for artifact in artifacts {
        assert_eq!(fs::read_to_string(&artifact).unwrap(), "leftover\n");
    }
}

#[cfg(unix)]
#[test]
fn recovery_refuses_temporary_files_it_did_not_write() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    old_canonical_deployment(&repo);
    let plan = json(&run(&repo, &["upgrade", "plan", "--json"]));
    let digest = plan["plan_digest"].as_str().unwrap();
    let apply = ["upgrade", "apply", "--confirm", digest];
    let recover = ["upgrade", "recover", "--plan", digest];
    let crash = |point: &str| {
        let crashed = command(&repo)
            .env("AETHYME_TEST_UPGRADE_CRASH", point)
            .args(apply)
            .output()
            .unwrap();
        assert_eq!(crashed.status.code(), Some(86), "{point}");
    };

    crash("after_replacements_prepared");
    let journal: Value =
        serde_json::from_slice(&fs::read(journal_file(&repo, digest)).unwrap()).unwrap();
    let entries = journal["entries"].as_array().unwrap();
    let updated = entries
        .iter()
        .find(|entry| !entry["before"].is_null())
        .expect("an updated file");
    let replacement = repo.join(updated["replacement_path"].as_str().unwrap());
    let prepared = fs::read(&replacement).unwrap();
    fs::write(&replacement, "someone else's bytes\n").unwrap();
    refused(&repo, &recover, "recovery replacement hash mismatch");
    fs::write(&replacement, prepared).unwrap();
    assert!(run(&repo, &recover).status.success());

    crash("after_marker");
    let recovery_file = repo.join(
        updated["replacement_path"]
            .as_str()
            .unwrap()
            .replace(".replacement", ".recovery"),
    );
    fs::write(&recovery_file, "not the before state\n").unwrap();
    refused(&repo, &recover, "is not the journaled before-state");
    fs::remove_file(&recovery_file).unwrap();

    // A created output whose transaction file reappeared is left in place.
    let marker = entries
        .iter()
        .find(|entry| entry["path"] == journal["marker_path"])
        .unwrap();
    assert!(marker["before"].is_null());
    let installed = repo.join(marker["path"].as_str().unwrap());
    let reappeared = repo.join(marker["replacement_path"].as_str().unwrap());
    fs::copy(&installed, &reappeared).unwrap();
    refused(
        &repo,
        &recover,
        "while its transaction temporary file also exists",
    );
    assert!(installed.is_file());
    fs::remove_file(&reappeared).unwrap();
    assert!(run(&repo, &recover).status.success());
    assert_eq!(git_status(&repo), "");
}

#[test]
fn committed_markers_that_cannot_be_current_block_the_plan_with_the_reason() {
    let temp = tmp_dir();
    let repo = repository(temp.path());
    let deployed = run(&repo, &["deploy"]);
    assert!(deployed.status.success());
    let marker = repo.join(".aethyme/repository.json");
    let original = fs::read_to_string(&marker).unwrap();
    let blockers = |contents: &str| {
        fs::write(&marker, contents).unwrap();
        commit_all(&repo, "rewrite the marker");
        json(&run(&repo, &["upgrade", "plan", "--json"]))["blockers"].to_string()
    };

    let mut value: Value = serde_json::from_str(&original).unwrap();
    value["applied_migrations"] = serde_json::json!([]);
    let incomplete = blockers(&value.to_string());
    assert!(
        incomplete.contains("is incomplete: required migration"),
        "{incomplete}"
    );
    value["schema_version"] = 99.into();
    let newer = blockers(&value.to_string());
    assert!(
        newer.contains("schema 99 is newer than supported schema"),
        "{newer}"
    );
    let garbage = blockers("not json\n");
    assert!(
        garbage.contains("is not a valid repository marker"),
        "{garbage}"
    );

    // At the current schema a hand-edited policy is reported, not rewritten.
    fs::write(&marker, &original).unwrap();
    fs::write(repo.join("CLAUDE.md"), "# Entirely ours\n").unwrap();
    commit_all(&repo, "hand-edit policy");
    let plan = json(&run(&repo, &["upgrade", "plan", "--json"]));
    let warnings = plan["warnings"].to_string();
    assert!(
        warnings.contains("customized policy CLAUDE.md is hand-edited"),
        "{warnings}"
    );
}
