//! Shared environments: which commit serves, who sees its address, and that
//! its verbs remove only its own containers.

use super::fixture::Fixture;

/// `base` is shared; `web` consumes it; `alone` does not.
const SHARED: &str = r#"
schema = 1
default_profile = "web"
[engine]
default = "docker"
[pools.envs]
limit = 8

[[profiles]]
name = "db"
units = 1
[[profiles.components]]
name = "db"
runtime = "container"
image = "postgres:16"
listen = true
container_port = 5432
destroy = "echo destroy-db >> '@RAN@'"

[[profiles]]
name = "web"
units = 1
uses_shared = ["base"]
[[profiles.components]]
name = "web"
runtime = "container"
image = "alpine:3.20"
destroy = "echo destroy-web >> '@RAN@'"

[[shared]]
name = "base"
profile = "db"
ref = "main"
"#;

fn deployed(fixture: &Fixture) -> Vec<(String, String)> {
    let list = fixture.ok(&["env", "shared", "list"]);
    assert_eq!(list["schema"], "aethyme.env-shared/v1");
    list["shared"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["phase"] == "active")
        .map(|s| {
            (
                s["env_id"].as_str().unwrap().to_string(),
                s["deployed_commit"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

#[test]
fn shared_verbs_need_a_known_action_and_name() {
    let fixture = Fixture::new(SHARED);
    for args in [
        ["env", "shared"].as_slice(),
        ["env", "shared", "up"].as_slice(),
        ["env", "shared", "start", "base"].as_slice(),
        ["env", "shared", "list", "base"].as_slice(),
    ] {
        let refused = fixture.refused(args, 2, "usage");
        assert_eq!(
            refused["message"],
            "env shared needs up|redeploy|destroy|preview <name>, or list"
        );
    }
    assert_eq!(fixture.changes(), Vec::<String>::new());
}

#[test]
fn a_shared_environment_is_brought_up_redeployed_and_destroyed_alone() {
    let fixture = Fixture::new(SHARED);
    let first = fixture.git(&["rev-parse", "HEAD"]);
    let consumer = fixture.up(&[]);
    let mine = fixture.recorded(&consumer, "web");
    // The consumer brought the shared environment up and was given its address.
    let passed = std::fs::read_to_string(fixture.fake.join("env-file")).unwrap();
    assert!(passed.contains("AETHYME_SHARED_BASE_PORT_DB="), "{passed}");

    let serving = deployed(&fixture);
    assert_eq!(serving.len(), 1, "{serving:?}");
    assert_eq!(serving[0].1, first);
    let up = fixture.ok(&["env", "shared", "up", "base"]);
    assert_eq!(up["env_id"], serving[0].0.as_str());
    assert_eq!(up["deployed_commit"], first.as_str());
    let text = fixture.run(&["env", "shared", "list"]);
    let text = String::from_utf8_lossy(&text.stdout);
    assert!(text.contains(&format!("active at {first}\n")), "{text}");

    let unchanged = fixture.ok(&["env", "shared", "redeploy", "base"]);
    assert_eq!(unchanged["result"]["outcome"], "unchanged", "{unchanged}");

    let old = fixture.recorded(&serving[0].0, "db");
    fixture.commit("change.txt", "two\n");
    let second = fixture.git(&["rev-parse", "HEAD"]);
    fixture.forget_calls();
    let moved = fixture.ok(&["env", "shared", "redeploy", "base"]);
    assert_eq!(moved["result"]["outcome"], "redeployed", "{moved}");
    assert_eq!(moved["result"]["to"], second.as_str());
    let serving = deployed(&fixture);
    assert_eq!(serving.len(), 1, "{serving:?}");
    assert_eq!(serving[0].1, second);
    assert!(!fixture.containers().contains(&old[0]));
    assert!(
        !fixture.changes().iter().any(|c| c.contains(&mine[0])),
        "{:?}",
        fixture.changes()
    );

    let new = fixture.recorded(&serving[0].0, "db");
    fixture.forget_calls();
    let destroyed = fixture.ok(&["env", "shared", "destroy", "base"]);
    assert_eq!(destroyed["phase"], "destroyed");
    assert_eq!(fixture.changes(), vec![format!("rm -f {}", new[0])]);
    assert_eq!(fixture.containers(), mine);
    assert_eq!(fixture.phase(&consumer), "active");
    fixture.assert_foreign_untouched();
}

#[test]
fn removing_a_consumers_worktree_leaves_the_shared_environment() {
    let fixture = Fixture::new(SHARED);
    let second = fixture.worktree("second");
    let consumer = fixture.up_in(&second, &[]);
    let theirs = fixture.recorded(&consumer, "web");
    let serving = deployed(&fixture);
    let shared = fixture.recorded(&serving[0].0, "db");
    std::fs::remove_dir_all(&second).unwrap();

    fixture.ok(&["env", "sweep"]);
    assert_eq!(fixture.phase(&consumer), "destroyed");
    assert_eq!(fixture.containers(), shared);
    assert!(!fixture.containers().contains(&theirs[0]));
    assert_eq!(deployed(&fixture), serving);
}

#[test]
fn a_preview_is_the_worktrees_own_and_leaves_the_serving_environment() {
    let fixture = Fixture::new(SHARED);
    fixture.ok(&["env", "shared", "up", "base"]);
    let serving = deployed(&fixture);
    let shared = fixture.containers();

    let preview = fixture.ok(&["env", "shared", "preview", "base"]);
    assert_eq!(preview["preview"], true);
    assert_eq!(preview["shared_name"], "base");
    let id = preview["env_id"].as_str().unwrap().to_string();
    assert_ne!(id, serving[0].0);
    assert_eq!(deployed(&fixture), serving);

    fixture.ok(&["env", "down", &id]);
    assert_eq!(fixture.containers(), shared);
}

#[test]
fn an_unapproved_shared_environment_starts_nothing() {
    let fixture = Fixture::new(SHARED);
    fixture.commit(
        ".aethyme/config.toml",
        "[environments]\nrequire_approval = true\n",
    );
    for action in ["up", "redeploy"] {
        fixture.refused(
            &["env", "shared", action, "base"],
            3,
            "environment_commands_not_approved",
        );
    }
    assert_eq!(fixture.changes(), Vec::<String>::new());
}
