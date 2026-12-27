//! `broker push`: a session publishes its own branch while it works.
//!
//! Every case runs against a local bare repository reached through a fake
//! `ssh` behind a GitHub-shaped `origin`, with a fake `gh` on `PATH`, so
//! nothing reaches GitHub.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

mod common;

const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");

const FAKE_SSH: &str = r#"#!/bin/sh
case "$*" in
  *git-upload-pack*) exec git-upload-pack "$AETHYME_TEST_GIT_REMOTE" ;;
  *git-receive-pack*) exec git-receive-pack "$AETHYME_TEST_GIT_REMOTE" ;;
esac
exit 64
"#;

/// Records its calls; `pr list` answers from a state file `pr create` writes.
const FAKE_GH: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$AETHYME_FAKE_GH_LOG"
state="$AETHYME_FAKE_PR_STATE"
if [ "$1" = "pr" ] && [ "$2" = "list" ]; then
  # Another repository's pull request on the same branch name is listed first.
  others=
  if [ -f "${state}.others" ]; then others=$(cat "${state}.others"); fi
  if [ -f "$state" ]; then
    branch=$(sed -n '1p' "$state")
    draft=$(sed -n '2p' "$state")
    printf '[%s{"number":7,"url":"https://github.com/acme/project/pull/7","state":"OPEN","headRefName":"%s","isDraft":%s,"isCrossRepository":false}]\n' "${others:+$others,}" "$branch" "$draft"
  else
    printf '[%s]\n' "$others"
  fi
  exit 0
fi
if [ "$1" = "pr" ] && [ "$2" = "view" ]; then
  if [ -f "${state}.fail-watch" ]; then
    printf 'synthetic observation failure\n' >&2
    exit 1
  fi
  if [ -f "${state}.slow-watch" ]; then
    exec sleep 10
  fi
  branch=$(sed -n '1p' "$state")
  draft=$(sed -n '2p' "$state")
  sha=$(git rev-parse "refs/heads/$branch") || exit 65
  printf '{"number":7,"url":"https://github.com/acme/project/pull/7","state":"OPEN","baseRefName":"main","headRefName":"%s","headRefOid":"%s","isDraft":%s,"comments":[],"reviews":[],"statusCheckRollup":[]}\n' "$branch" "$sha" "$draft"
  exit 0
fi
if [ "$1" = "pr" ] && [ "$2" = "create" ]; then
  shift 2
  branch=
  draft=false
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --head) branch="$2"; shift 2 ;;
      --draft) draft=true; shift ;;
      *) shift ;;
    esac
  done
  printf '%s\n%s\n' "$branch" "$draft" > "$state"
  printf 'https://github.com/acme/project/pull/7\n'
  exit 0
fi
exit 64
"#;

fn git_output(cwd: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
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
    String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_string()
}

fn git(cwd: &Path, args: &[&str]) {
    git_output(cwd, args);
}

fn write_executable(path: &Path, contents: &str) {
    std::fs::write(path, contents).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

struct Fixture {
    storage: common::FixtureRepository,
    repo: PathBuf,
    remote: PathBuf,
    bin: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp_repo = tempfile::tempdir().unwrap();
        let storage = common::FixtureRepository::from_tempdir(temp_repo);
        let repo = storage.path().to_path_buf();
        let remote = storage.owner_path().join("remote.git");
        let bin = storage.owner_path().join("bin");
        for dir in [&repo, &remote, &bin] {
            std::fs::create_dir_all(dir).unwrap();
        }
        for (name, body) in [("ssh", FAKE_SSH), ("gh", FAKE_GH)] {
            let path = bin.join(name);
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        git(&remote, &["init", "--bare", "-q", "-b", "main"]);
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(
            repo.join(".gitignore"),
            ".aethyme/*\n!.aethyme/config.toml\n",
        )
        .unwrap();
        std::fs::write(repo.join("tracked.txt"), "base\n").unwrap();
        git(&repo, &["add", ".gitignore", "tracked.txt"]);
        git(&repo, &["commit", "-qm", "init"]);
        git(
            &repo,
            &["remote", "add", "origin", "git@github.com:acme/project.git"],
        );
        let ssh = bin.join("ssh");
        let quoted_ssh = ssh.to_str().unwrap().replace('\'', "'\\''");
        let ssh_command = format!("sh '{quoted_ssh}'");
        git(&repo, &["config", "core.sshCommand", &ssh_command]);
        let fixture = Self {
            storage,
            repo,
            remote,
            bin,
        };
        fixture.git_env(&["push", "-qu", "origin", "main"]);
        fixture
    }

    /// Git with the fake ssh's remote in the environment.
    fn git_env(&self, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(&self.repo)
            .env("AETHYME_TEST_GIT_REMOTE", &self.remote)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn authorize(&self, enabled: bool) {
        std::fs::create_dir_all(self.repo.join(".aethyme")).unwrap();
        std::fs::write(
            self.repo.join(".aethyme/config.toml"),
            format!("[delivery]\npush_session_branches = {enabled}\n"),
        )
        .unwrap();
        git(&self.repo, &["add", ".aethyme/config.toml"]);
        git(&self.repo, &["commit", "-qm", "delivery policy"]);
        self.git_env(&["push", "-q", "origin", "main"]);
    }

    fn set_config_raw(&self, text: &str) {
        std::fs::create_dir_all(self.repo.join(".aethyme")).unwrap();
        std::fs::write(self.repo.join(".aethyme/config.toml"), text).unwrap();
        git(&self.repo, &["add", ".aethyme/config.toml"]);
        git(&self.repo, &["commit", "-qm", "set PR policy"]);
        self.git_env(&["push", "-q", "origin", "main"]);
        self.git_env(&["fetch", "-q", "origin"]);
    }

    fn set_pr_open_as_raw(&self, value: &str) {
        let existing = std::fs::read_to_string(self.repo.join(".aethyme/config.toml")).unwrap();
        self.set_config_raw(&format!(
            "{}\n[broker.pr]\nopen_as = {value}\n",
            existing.trim_end()
        ));
    }

    fn broker(&self) -> common::FixtureBroker {
        common::open_fixture_repository_broker(&self.storage).unwrap()
    }

    /// A live session with one committed change. Returns (id, worktree).
    fn session_with_commit(&self) -> (i64, PathBuf) {
        let session = self.broker().start_worktree("push early", None).unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        self.commit(&worktree, "feature.txt", "one\n", "feat: first step");
        (session.id, worktree)
    }

    fn install_relative_pre_push_hook(&self, checkout: &Path, contents: &str) {
        let hooks = checkout.join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        write_executable(&hooks.join("pre-push"), contents);
    }

    fn select_relative_hooks_path(&self) {
        git(&self.repo, &["config", "core.hooksPath", "hooks"]);
    }

    fn enable_hooks_outside_lock(&self) {
        let config = self.repo.join(".aethyme/config.toml");
        let existing = std::fs::read_to_string(&config).unwrap();
        assert!(!existing.contains("[coordination]"));
        std::fs::write(
            &config,
            format!(
                "{}\n[coordination]\nhooks_outside_lock = true\n",
                existing.trim_end()
            ),
        )
        .unwrap();
        git(&self.repo, &["add", ".aethyme/config.toml"]);
        git(
            &self.repo,
            &["commit", "-qm", "enable outside-lock hook check"],
        );
        self.git_env(&["push", "-q", "origin", "main"]);
    }

    fn advanced_push(&self, session: i64, worktree: &Path) -> Output {
        let session_id = session.to_string();
        let branch = self.broker().store().session(session).unwrap().branch;
        let head = git_output(worktree, &["rev-parse", "HEAD"]);
        let refspec = format!("{head}:refs/heads/{branch}");
        self.run(&[
            "advanced",
            "git",
            "--session",
            &session_id,
            "--repo",
            "acme/project",
            "--effect",
            "write",
            "--reason",
            "verify pre-push hook behavior",
            "--",
            "push",
            "origin",
            &refspec,
        ])
    }

    /// Replace the session branch on the remote with the worktree's HEAD
    /// through `broker advanced git`, as an agent publishing a rewrite does.
    fn advanced_force_push(&self, session: i64, worktree: &Path) -> Output {
        let session_id = session.to_string();
        let branch = self.broker().store().session(session).unwrap().branch;
        let head = git_output(worktree, &["rev-parse", "HEAD"]);
        let refspec = format!("+{head}:refs/heads/{branch}");
        self.run(&[
            "advanced",
            "git",
            "--session",
            &session_id,
            "--repo",
            "acme/project",
            "--effect",
            "destructive",
            "--destructive",
            "--reason",
            "publish a rewritten session branch",
            "--",
            "push",
            "origin",
            &refspec,
        ])
    }

    /// The oid `broker push` leases a rewrite against for `session`.
    fn recorded_push(&self, session: i64) -> Option<String> {
        self.broker()
            .store()
            .meta_get(&format!("session_push.{session}.oid"))
            .unwrap()
    }

    /// Overwrite that oid, as a binary that predates recording
    /// `broker advanced git` pushes would have left it.
    fn set_recorded_push(&self, session: i64, oid: &str) {
        self.broker()
            .store()
            .meta_set(&format!("session_push.{session}.oid"), oid)
            .unwrap();
    }

    /// Journaled `broker push` operations, oldest first.
    fn session_push_operations(&self) -> Vec<aethyme_broker::CoordinatedOperation> {
        self.broker()
            .store()
            .coordinated_operations()
            .unwrap()
            .into_iter()
            .filter(|operation| operation.scope.starts_with("session-push:"))
            .collect()
    }

    /// Another clone replaces the remote session branch with its own commit
    /// on top of `main`, which the session branch does not contain.
    fn replace_remote_branch_from_main(&self, branch: &str) -> String {
        let outsider = self.storage.owner_path().join("replacer");
        git(
            self.storage.owner_path(),
            &[
                "clone",
                "-q",
                self.remote.to_str().unwrap(),
                outsider.to_str().unwrap(),
            ],
        );
        self.commit(&outsider, "replaced.txt", "theirs\n", "replacement work");
        git(
            &outsider,
            &[
                "push",
                "-qf",
                "origin",
                &format!("HEAD:refs/heads/{branch}"),
            ],
        );
        git_output(&outsider, &["rev-parse", "HEAD"])
    }

    fn commit(&self, worktree: &Path, file: &str, body: &str, message: &str) {
        std::fs::write(worktree.join(file), body).unwrap();
        git(worktree, &["add", file]);
        git(worktree, &["commit", "-qm", message]);
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with_env(args, &[])
    }

    fn run_with_env(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let broker = self.broker();
        let mut command = common::broker_cli(CLI, args);
        command.envs(env.iter().copied());
        command
            .current_dir(&self.repo)
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.bin.display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .env("AETHYME_TEST_GIT_REMOTE", &self.remote)
            .env(
                "AETHYME_TEST_HOOK_LOG",
                self.storage.owner_path().join("hook-log"),
            )
            .env(
                "AETHYME_FAKE_GH_LOG",
                self.storage.owner_path().join("gh-log"),
            )
            .env(
                "AETHYME_FAKE_PR_STATE",
                self.storage.owner_path().join("pr-state"),
            );
        broker
            .configure_storage_context_for_child(&mut command)
            .unwrap();
        drop(broker);
        command.output().unwrap()
    }

    fn push(&self, session: i64, extra: &[&str]) -> Output {
        let id = session.to_string();
        let mut args = vec!["push", "--session", id.as_str(), "--json"];
        args.extend_from_slice(extra);
        self.run(&args)
    }

    fn remote_branch(&self, branch: &str) -> Option<String> {
        let output = Command::new("git")
            .args([
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{branch}"),
            ])
            .current_dir(&self.remote)
            .output()
            .unwrap();
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    fn gh_log(&self) -> String {
        std::fs::read_to_string(self.storage.owner_path().join("gh-log")).unwrap_or_default()
    }

    /// Another clone lands a commit on the remote's default branch. This
    /// repository's `origin/main` moves only when something fetches it, so it
    /// shows whether a push fetched.
    fn land_on_remote_only(&self, name: &str) -> String {
        let other = self.storage.owner_path().join(format!("other-{name}"));
        git(
            self.storage.owner_path(),
            &[
                "clone",
                "-q",
                self.remote.to_str().unwrap(),
                other.to_str().unwrap(),
            ],
        );
        std::fs::write(other.join(format!("{name}.txt")), "landed\n").unwrap();
        git(&other, &["add", "."]);
        git(&other, &["commit", "-qm", "merged elsewhere"]);
        git(&other, &["push", "-q", "origin", "main"]);
        git_output(&other, &["rev-parse", "HEAD"])
    }

    fn tracking_main(&self) -> String {
        git_output(&self.repo, &["rev-parse", "refs/remotes/origin/main"])
    }

    fn default_branch_fetch_record(&self) -> Option<String> {
        self.broker()
            .store()
            .meta_get(DEFAULT_BRANCH_FETCH_KEY)
            .unwrap()
    }

    fn record_default_branch_fetch(&self, value: &str) {
        self.broker()
            .store()
            .meta_set(DEFAULT_BRANCH_FETCH_KEY, value)
            .unwrap();
    }

    /// Journaled fetches of the default branch into `origin/main`.
    fn default_branch_fetches(&self) -> usize {
        self.broker()
            .store()
            .coordinated_operations()
            .unwrap()
            .into_iter()
            .filter(|operation| {
                operation.command_json.contains("\"fetch\"")
                    && operation.command_json.contains("refs/remotes/origin/main")
            })
            .count()
    }

    /// The push plan unknown-outcome recovery reads, from the last journaled
    /// session-branch push.
    fn last_push_plan(&self) -> serde_json::Value {
        let operation = self
            .broker()
            .store()
            .coordinated_operations()
            .unwrap()
            .into_iter()
            .rev()
            .find(|operation| operation.scope.starts_with("session-push:"))
            .expect("a session push is journaled");
        let details: serde_json::Value =
            serde_json::from_str(operation.details_json.as_deref().unwrap()).unwrap();
        details["push_reconciliation"].clone()
    }
}

/// Where the broker records its last default-branch fetch for `origin/main`.
const DEFAULT_BRANCH_FETCH_KEY: &str =
    "default_branch_fetch.refs/remotes/origin/main.started_at_ms";

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// The first real pushes reported 3,687-5,171 "uncommitted files": every
/// file of one untracked build folder, counted separately. The count exists
/// to show uncommitted work, so it counts as `git status` shows it.
#[test]
fn an_untracked_folder_counts_once_and_ignored_files_not_at_all() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    fixture.commit(&worktree, ".gitignore", "ignored-build/\n", "chore: ignore");
    let build = worktree.join("target/debug");
    std::fs::create_dir_all(&build).unwrap();
    for index in 0..1_000 {
        std::fs::write(build.join(format!("object-{index}.o")), "x").unwrap();
    }
    std::fs::create_dir_all(worktree.join("ignored-build")).unwrap();
    std::fs::write(worktree.join("ignored-build/cache.bin"), "x").unwrap();
    std::fs::write(worktree.join("feature.txt"), "edited\n").unwrap();

    let report = json(&fixture.push(session, &[]));
    assert_eq!(report["uncommitted"]["modified"], 1, "{report}");
    assert_eq!(report["uncommitted"]["untracked_entries"], 1, "{report}");
    assert_eq!(report["uncommitted_files"], 2, "{report}");
    assert_eq!(
        report["uncommitted"]["sample"],
        serde_json::json!(["feature.txt", "target/"]),
        "{report}"
    );

    let id = session.to_string();
    let human = fixture.run(&["push", "--session", id.as_str()]);
    assert!(human.status.success(), "{human:?}");
    let human = String::from_utf8_lossy(&human.stdout);
    let human_line = human
        .lines()
        .find(|line| line.contains("Not pushed"))
        .unwrap_or_else(|| panic!("no uncommitted line in: {human}"));
    assert!(
        human_line.contains("1 modified, 1 untracked (feature.txt, target/)"),
        "{human_line}"
    );
}

fn json(output: &Output) -> serde_json::Value {
    assert!(
        output.status.success(),
        "stderr: {}\nstdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// A repository that has not opted in is refused, nothing is sent, and the
/// refusal names the key that would authorize it.
#[test]
fn push_is_refused_until_the_repository_authorizes_it() {
    let fixture = Fixture::new();
    let (session, _) = fixture.session_with_commit();
    let branch = fixture.broker().store().session(session).unwrap().branch;

    let refused = fixture.push(session, &[]);
    assert!(!refused.status.success());
    assert!(
        json_error::message(&refused).contains("delivery.push_session_branches"),
        "{}",
        json_error::message(&refused)
    );
    assert_eq!(fixture.remote_branch(&branch), None);

    // Enabling it in a worktree is not authorization: only the default branch is.
    fixture.authorize(false);
    let refused_again = fixture.push(session, &[]);
    assert!(!refused_again.status.success());
    assert!(json_error::message(&refused_again).contains("delivery.push_session_branches"));
    assert_eq!(fixture.remote_branch(&branch), None);
}

#[test]
fn an_authorized_push_publishes_the_session_branch_and_records_it() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    std::fs::write(worktree.join("scratch.txt"), "not committed\n").unwrap();

    let report = json(&fixture.push(session, &[]));
    let head = git_output(&worktree, &["rev-parse", "HEAD"]);
    let branch = report["branch"].as_str().unwrap().to_string();
    assert!(branch.starts_with("agent/"), "{branch}");
    assert_eq!(report["pushed_oid"], head);
    assert_eq!(report["previous_remote_oid"], serde_json::Value::Null);
    assert_eq!(report["commits_pushed"], 1);
    assert_eq!(report["uncommitted_files"], 1);
    assert_eq!(report["pr"], serde_json::Value::Null);
    assert_eq!(
        fixture.remote_branch(&branch).as_deref(),
        Some(head.as_str())
    );

    let mut broker = fixture.broker();
    let pushed = broker
        .store()
        .events_after(0, i64::MAX)
        .unwrap()
        .into_iter()
        .find(|event| event.kind == "broker.session.pushed")
        .expect("push event");
    assert!(pushed.payload_json.unwrap().contains(&head));
    let state = broker.session_push_state(session).unwrap();
    assert_eq!(state.unpushed_commits, 0);
    assert_eq!(state.remote_oid.as_deref(), Some(head.as_str()));
}

#[test]
fn advance_validates_then_publishes_only_a_clean_committed_head() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    let id = session.to_string();
    let branch = fixture.broker().store().session(session).unwrap().branch;
    let run = || fixture.run(&["advance", "--session", &id, "--json"]);

    let scratch = worktree.join("scratch.txt");
    std::fs::write(&scratch, "uncommitted\n").unwrap();
    let refused = run();
    assert_eq!(
        refused.status.code(),
        Some(i32::from(aethyme_broker::exit_status::REFUSED))
    );
    let blocked: serde_json::Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(blocked["state"], "blocked");
    assert!(
        blocked["next_action"]
            .as_str()
            .unwrap()
            .ends_with("status --short")
    );
    assert_eq!(fixture.remote_branch(&branch), None);

    std::fs::remove_file(scratch).unwrap();
    let trace = fixture.storage.owner_path().join("advance-git.jsonl");
    let published = json(&fixture.run_with_env(
        &["advance", "--session", &id, "--json"],
        &[("GIT_TRACE2_EVENT", trace.to_str().unwrap())],
    ));
    let head = git_output(&worktree, &["rev-parse", "HEAD"]);
    // The write path still counts newly published commits. State validation
    // must not run the same history walk before deciding to publish.
    let trace = std::fs::read_to_string(trace).unwrap();
    let history_walks = trace
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|event| {
            let args = &event["argv"];
            event["event"] == "start"
                && args[1] == "log"
                && args[2] == "--format=%H%x1f%ct%x1f%s"
                && args[3] == head
                && args[4] == "--not"
                && args[5] == "--remotes"
        })
        .count();
    assert_eq!(history_walks, 1, "expected one push history walk: {trace}");
    let local_ref = format!("refs/heads/{branch}");
    let tracking_ref = format!("refs/remotes/origin/{branch}");
    let batched_tip_reads = trace
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|event| {
            let args = &event["argv"];
            event["event"] == "start"
                && args[1] == "for-each-ref"
                && args[4] == local_ref
                && args[5] == tracking_ref
        })
        .count();
    assert_eq!(
        batched_tip_reads, 2,
        "advance and push each observe both tips"
    );
    assert_eq!(published["schema"], "aethyme.broker-advance/v1");
    assert_eq!(published["state"], "published");
    assert_eq!(published["pushed_head"], head);
    assert_eq!(
        published["next_action"],
        format!("aethyme broker submit --session {id}")
    );
    assert_eq!(
        fixture.remote_branch(&branch).as_deref(),
        Some(head.as_str())
    );

    let operation_count = fixture.session_push_operations().len();
    let already_current = json(&run());
    assert_eq!(already_current["state"], "ready");
    assert_eq!(fixture.session_push_operations().len(), operation_count);
}

#[test]
fn advance_routes_a_non_publishing_repository_to_validation() {
    let fixture = Fixture::new();
    fixture.authorize(false);
    let (session, _) = fixture.session_with_commit();
    let id = session.to_string();
    let report = json(&fixture.run(&["advance", "--session", &id, "--json"]));
    assert_eq!(report["state"], "ready");
    assert_eq!(
        report["next_action"],
        format!("aethyme broker submit --session {id}")
    );
    assert!(fixture.session_push_operations().is_empty());
}

/// A session push names one exact branch through a configured remote, so it
/// holds only that branch's lane and still updates the branch's tracking ref
/// (which the unpushed-commit count reads). A configured `core.sshCommand`
/// could reroute the transport, so the fixture's other tests keep the
/// repository-wide spelling; here the fake `ssh` on `PATH` reaches the remote.
#[test]
fn a_session_push_holds_only_its_branch_lane_when_the_profile_is_proven() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    // Only the CLI run below puts the fake `ssh` on `PATH`.
    git(&fixture.repo, &["config", "--unset", "core.sshCommand"]);

    let report = json(&fixture.push(session, &[]));
    let head = git_output(&worktree, &["rev-parse", "HEAD"]);
    let branch = report["branch"].as_str().unwrap().to_string();
    assert_eq!(report["pushed_oid"], head);
    assert_eq!(
        fixture.remote_branch(&branch).as_deref(),
        Some(head.as_str())
    );

    let mut broker = fixture.broker();
    let state = broker.session_push_state(session).unwrap();
    assert_eq!(state.unpushed_commits, 0);
    assert_eq!(state.remote_oid.as_deref(), Some(head.as_str()));
    let operation = broker
        .store()
        .coordinated_operations()
        .unwrap()
        .into_iter()
        .rev()
        .find(|operation| operation.scope.starts_with("session-push:refs/heads/"))
        .expect("a session push is journaled");
    let command: Vec<String> = serde_json::from_str(&operation.command_json).unwrap();
    let refspec = format!("{head}:refs/heads/{branch}");
    assert_eq!(
        command,
        [
            "git",
            "push",
            "--no-follow-tags",
            "--porcelain",
            "--",
            "origin",
            refspec.as_str(),
        ]
    );
    let details: serde_json::Value =
        serde_json::from_str(operation.details_json.as_deref().unwrap()).unwrap();
    let lock_key = details["coordination_timing"]["lock_key"].as_str().unwrap();
    assert!(
        lock_key.ends_with(&format!("::git-ref/refs/heads/{branch}")),
        "{lock_key}"
    );
    assert_eq!(details["coordination_timing"]["narrow_lane"], "taken");
    assert_eq!(details["coordination_timing"]["narrow_lane_kind"], "push");
    assert!(details["coordination_timing"]["narrow_lane_unavailable_reason"].is_null());
}

/// The journaled lane decision of the newest session push.
fn last_session_push(fixture: &Fixture) -> (Vec<String>, serde_json::Value) {
    let operation = fixture
        .broker()
        .store()
        .coordinated_operations()
        .unwrap()
        .into_iter()
        .rev()
        .find(|operation| operation.scope.starts_with("session-push:refs/heads/"))
        .expect("a session push is journaled");
    let command = serde_json::from_str(&operation.command_json).unwrap();
    let details: serde_json::Value =
        serde_json::from_str(operation.details_json.as_deref().unwrap()).unwrap();
    (command, details["coordination_timing"].clone())
}

/// `extensions.worktreeConfig` (set by `git sparse-checkout` and editors on
/// repositories with linked worktrees) kept every session push in the busiest
/// repository on the repository-wide lane. It no longer does.
#[test]
fn a_worktree_config_extension_does_not_widen_a_session_push() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    git(&fixture.repo, &["config", "--unset", "core.sshCommand"]);
    git(
        &fixture.repo,
        &["config", "extensions.worktreeConfig", "true"],
    );

    let report = json(&fixture.push(session, &[]));
    let head = git_output(&worktree, &["rev-parse", "HEAD"]);
    let branch = report["branch"].as_str().unwrap().to_string();
    assert_eq!(report["pushed_oid"], head);
    let (command, timing) = last_session_push(&fixture);
    assert_eq!(command[2], "--no-follow-tags", "{command:?}");
    let lock_key = timing["lock_key"].as_str().unwrap();
    assert!(
        lock_key.ends_with(&format!("::git-ref/refs/heads/{branch}")),
        "{lock_key}"
    );
    assert_eq!(timing["narrow_lane"], "taken");
}

/// `extensions.relativeWorktrees` (Git's `worktree add --relative-paths`)
/// only changes how linked worktrees and the common directory point at each
/// other. It writes no ref and reroutes no transport, so a repository that
/// uses it keeps its session pushes on the narrow lane, and with that the
/// pre-push hook outside the lanes. The lane key is the common directory's
/// device and inode, which the relative link resolves to as the absolute one
/// did.
#[test]
fn a_relative_worktrees_extension_does_not_widen_a_session_push() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    git(&fixture.repo, &["config", "--unset", "core.sshCommand"]);
    // Git only honours an extension in a version 1 repository.
    git(
        &fixture.repo,
        &["config", "core.repositoryformatversion", "1"],
    );
    git(
        &fixture.repo,
        &["config", "extensions.relativeWorktrees", "true"],
    );
    git(&fixture.repo, &["worktree", "repair", "--relative-paths"]);
    let link = std::fs::read_to_string(worktree.join(".git")).unwrap();
    let target = link.trim().strip_prefix("gitdir:").unwrap().trim();
    assert!(
        !Path::new(target).is_absolute(),
        "the fixture must use a relative worktree link: {link}"
    );

    let report = json(&fixture.push(session, &[]));
    let head = git_output(&worktree, &["rev-parse", "HEAD"]);
    let branch = report["branch"].as_str().unwrap().to_string();
    assert_eq!(report["pushed_oid"], head);
    assert_eq!(
        fixture.remote_branch(&branch).as_deref(),
        Some(head.as_str())
    );
    let (command, timing) = last_session_push(&fixture);
    assert_eq!(command[2], "--no-follow-tags", "{command:?}");
    let lock_key = timing["lock_key"].as_str().unwrap();
    assert!(
        lock_key.ends_with(&format!("::git-ref/refs/heads/{branch}")),
        "{lock_key}"
    );
    assert_eq!(timing["narrow_lane"], "taken");
}

/// A session push kept on the repository-wide lane journals why, with a
/// stable reason code, instead of silently using the old spelling.
#[test]
fn a_session_push_kept_wide_journals_its_reason() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, _worktree) = fixture.session_with_commit();
    // The fixture's `core.sshCommand` reroutes the transport.
    let report = json(&fixture.push(session, &[]));
    assert!(report["pushed_oid"].is_string(), "{report}");
    let (command, timing) = last_session_push(&fixture);
    assert_eq!(command.len(), 4, "the old spelling: {command:?}");
    assert_eq!(timing["narrow_lane"], "unavailable");
    assert_eq!(timing["narrow_lane_kind"], "push");
    assert_eq!(
        timing["narrow_lane_unavailable_reason"],
        "custom_ssh_command"
    );
    assert!(timing["queue_wait_ms"].is_i64(), "{timing}");
    assert!(timing["git_common_lane_wait_ms"].is_i64(), "{timing}");
}

/// The strict spelling typed explicitly, in a repository whose configuration
/// cannot prove its footprint (here `core.sshCommand`), runs on the
/// repository-wide lane as it did before narrow lanes existed, instead of
/// being refused.
#[test]
fn an_explicit_strict_push_in_an_unproven_repository_runs_wide() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    let branch = fixture.broker().store().session(session).unwrap().branch;
    let head = git_output(&worktree, &["rev-parse", "HEAD"]);
    let refspec = format!("{head}:refs/heads/{branch}");
    let id = session.to_string();
    let output = fixture.run(&[
        "advanced",
        "git",
        "--session",
        &id,
        "--repo",
        "acme/project",
        "--effect",
        "write",
        "--reason",
        "explicit strict spelling",
        "--",
        "push",
        "--no-follow-tags",
        "--porcelain",
        "--",
        "origin",
        &refspec,
    ]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        fixture.remote_branch(&branch).as_deref(),
        Some(head.as_str())
    );
    let operation = fixture
        .broker()
        .store()
        .coordinated_operations()
        .unwrap()
        .into_iter()
        .rev()
        .find(|operation| operation.command_json.contains("--porcelain"))
        .expect("the explicit push is journaled");
    assert_eq!(operation.scope, "repository");
    let details: serde_json::Value =
        serde_json::from_str(operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(
        details["coordination_timing"]["lock_key"].as_str(),
        Some(operation.repository.as_str())
    );
}

/// The strict spelling passes `--no-follow-tags`. A repository that follows
/// tags on push keeps the historical spelling, so `broker push` does not
/// silently stop publishing the tags Git would have followed.
#[test]
fn a_repository_that_follows_tags_keeps_the_historical_session_push() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    git(&fixture.repo, &["config", "--unset", "core.sshCommand"]);
    git(&fixture.repo, &["config", "push.followTags", "true"]);

    let report = json(&fixture.push(session, &[]));
    let head = git_output(&worktree, &["rev-parse", "HEAD"]);
    let branch = report["branch"].as_str().unwrap().to_string();
    assert_eq!(report["pushed_oid"], head);
    let operation = fixture
        .broker()
        .store()
        .coordinated_operations()
        .unwrap()
        .into_iter()
        .rev()
        .find(|operation| operation.scope.starts_with("session-push:refs/heads/"))
        .expect("a session push is journaled");
    let command: Vec<String> = serde_json::from_str(&operation.command_json).unwrap();
    let refspec = format!("{head}:refs/heads/{branch}");
    assert_eq!(command, ["git", "push", "origin", refspec.as_str()]);
    let details: serde_json::Value =
        serde_json::from_str(operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(
        details["coordination_timing"]["narrow_lane_unavailable_reason"],
        "push_follow_tags"
    );
}

/// An ambient `GIT_INDEX_FILE` could point the commit at another index, so the
/// broker cannot prove the commit is confined to the session branch and keeps
/// the repository-wide lane. The same commit without it narrows.
#[test]
fn a_commit_under_an_ambient_index_override_keeps_the_repository_lane() {
    let fixture = Fixture::new();
    let (session, worktree) = fixture.session_with_commit();
    // The broker's own `git commit` needs an identity of its own.
    git(&fixture.repo, &["config", "user.name", "t"]);
    git(&fixture.repo, &["config", "user.email", "t@t"]);
    let branch = fixture.broker().store().session(session).unwrap().branch;
    let id = session.to_string();
    let index = format!(
        "{}/index",
        git_output(&worktree, &["rev-parse", "--absolute-git-dir"])
    );
    let commit = |file: &str, env: &[(&str, &str)]| {
        std::fs::write(worktree.join(file), "x\n").unwrap();
        git(&worktree, &["add", file]);
        let output = fixture.run_with_env(
            &[
                "advanced",
                "git",
                "--session",
                &id,
                "--reason",
                "index override",
                "--",
                "commit",
                "-qm",
                file,
            ],
            env,
        );
        assert!(output.status.success(), "{}", stderr(&output));
    };
    commit("plain.txt", &[]);
    commit("override.txt", &[("GIT_INDEX_FILE", index.as_str())]);
    let decisions: Vec<(serde_json::Value, serde_json::Value)> = fixture
        .broker()
        .store()
        .coordinated_operations()
        .unwrap()
        .into_iter()
        .filter(|operation| operation.command_json.contains("\"commit\""))
        .map(|operation| {
            let details: serde_json::Value =
                serde_json::from_str(operation.details_json.as_deref().unwrap()).unwrap();
            let timing = &details["coordination_timing"];
            (
                timing["narrow_lane"].clone(),
                timing["narrow_lane_unavailable_reason"].clone(),
            )
        })
        .collect();
    assert_eq!(
        decisions,
        [
            (serde_json::json!("taken"), serde_json::Value::Null),
            (
                serde_json::json!("unavailable"),
                serde_json::json!("ambient_git_override")
            ),
        ]
    );
    let scopes: Vec<String> = fixture
        .broker()
        .store()
        .coordinated_operations()
        .unwrap()
        .into_iter()
        .filter(|operation| operation.command_json.contains("\"commit\""))
        .map(|operation| operation.scope)
        .collect();
    assert_eq!(
        scopes,
        [
            format!("session-commit:refs/heads/{branch}"),
            "repository".to_string()
        ]
    );
}

/// Rebasing or amending rewrites the branch; the next push replaces only
/// what this session pushed last.
#[test]
fn a_rewritten_branch_is_replaced_under_a_lease_on_the_last_push() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    let first = json(&fixture.push(session, &[]));
    git(
        &worktree,
        &["commit", "--amend", "-qm", "feat: first step, reworded"],
    );

    let second = json(&fixture.push(session, &[]));
    let head = git_output(&worktree, &["rev-parse", "HEAD"]);
    assert_eq!(second["previous_remote_oid"], first["pushed_oid"]);
    assert_eq!(second["pushed_oid"], head);
    let branch = second["branch"].as_str().unwrap();
    assert_eq!(
        fixture.remote_branch(branch).as_deref(),
        Some(head.as_str())
    );
}

/// Someone else moved the remote branch after our last push. Our rewrite must
/// not clobber it.
#[test]
fn the_lease_refuses_when_the_remote_branch_moved_underneath() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    let first = json(&fixture.push(session, &[]));
    let branch = first["branch"].as_str().unwrap().to_string();

    let outsider = fixture.storage.owner_path().join("outsider");
    git(
        fixture.storage.owner_path(),
        &[
            "clone",
            "-q",
            fixture.remote.to_str().unwrap(),
            outsider.to_str().unwrap(),
        ],
    );
    git(&outsider, &["checkout", "-q", &branch]);
    fixture.commit(&outsider, "theirs.txt", "theirs\n", "someone else's work");
    git(&outsider, &["push", "-q", "origin", &branch]);
    let theirs = git_output(&outsider, &["rev-parse", "HEAD"]);

    git(&worktree, &["commit", "--amend", "-qm", "feat: rewritten"]);
    let refused = fixture.push(session, &[]);
    assert_eq!(refused.status.code(), Some(3), "{}", stderr(&refused));
    let message = json_error::message(&refused);
    assert!(
        message.contains(&theirs) && message.contains("this session did not push"),
        "{message}"
    );
    assert!(
        message.contains(&format!(
            "`git fetch origin {branch} && git log HEAD..{theirs}`"
        )) && message.contains(&format!(
            "`git fetch origin {branch} && git merge {theirs}`, then \
             `aethyme broker push --session {session}`"
        )) && !message.contains("broker sync"),
        "{message}"
    );
    assert_eq!(
        fixture.remote_branch(&branch).as_deref(),
        Some(theirs.as_str())
    );
    // The lease was decided against the oid recorded last, and the push
    // lock's read showed the remote elsewhere: Git never ran the push.
    let operations = fixture.session_push_operations();
    let (first_push, refusals) = operations.split_first().unwrap();
    assert_eq!(first_push.status.as_str(), "succeeded");
    assert_eq!(refusals.len(), 1, "{refusals:?}");
    let refusal = &refusals[0];
    assert_eq!(refusal.status.as_str(), "failed");
    assert_eq!(refusal.exit_code, None);
    let details: serde_json::Value =
        serde_json::from_str(refusal.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(
        details["reason"], "remote_tip_revalidation_failed",
        "{details}"
    );
    assert_eq!(details["observed_sha"], theirs.as_str(), "{details}");
}

/// The remote moved past the session's last `broker push` through this
/// session's own `broker advanced git` push, and HEAD builds on it: a plain
/// push, whatever oid was recorded. Before, the push leased against the
/// stale recorded oid and Git refused it with "stale info" on every retry.
#[test]
fn a_remote_ahead_by_this_sessions_own_advanced_push_gets_a_plain_push() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    let first = json(&fixture.push(session, &[]));
    let branch = first["branch"].as_str().unwrap().to_string();
    let first_oid = first["pushed_oid"].as_str().unwrap().to_string();

    git(
        &worktree,
        &["commit", "--amend", "-qm", "feat: first step, reworded"],
    );
    let advanced = fixture.advanced_force_push(session, &worktree);
    assert!(advanced.status.success(), "{}", stderr(&advanced));
    let rewritten = git_output(&worktree, &["rev-parse", "HEAD"]);
    // The advanced push keeps the recorded oid current at the source ...
    assert_eq!(
        fixture.recorded_push(session).as_deref(),
        Some(rewritten.as_str())
    );
    // ... and the reader does not depend on it: an older binary left it
    // at the first push.
    fixture.set_recorded_push(session, &first_oid);
    fixture.commit(&worktree, "second.txt", "two\n", "feat: second step");

    let report = json(&fixture.push(session, &[]));
    let head = git_output(&worktree, &["rev-parse", "HEAD"]);
    assert_eq!(report["pushed_oid"], head);
    assert_eq!(report["previous_remote_oid"], rewritten.as_str());
    assert_eq!(
        fixture.remote_branch(&branch).as_deref(),
        Some(head.as_str())
    );
    assert_eq!(
        fixture.recorded_push(session).as_deref(),
        Some(head.as_str())
    );
}

/// A rebase after such an advanced push: the remote holds a tip this
/// session's journaled push sent, so the lease may expect it even though the
/// recorded oid is older.
#[test]
fn a_rebase_after_an_advanced_push_leases_against_the_journal_proven_tip() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    let first = json(&fixture.push(session, &[]));
    let branch = first["branch"].as_str().unwrap().to_string();
    let first_oid = first["pushed_oid"].as_str().unwrap().to_string();

    git(
        &worktree,
        &["commit", "--amend", "-qm", "feat: reworded once"],
    );
    let advanced = fixture.advanced_force_push(session, &worktree);
    assert!(advanced.status.success(), "{}", stderr(&advanced));
    let rewritten = git_output(&worktree, &["rev-parse", "HEAD"]);
    fixture.set_recorded_push(session, &first_oid);
    git(
        &worktree,
        &["commit", "--amend", "-qm", "feat: reworded twice"],
    );

    let report = json(&fixture.push(session, &[]));
    let head = git_output(&worktree, &["rev-parse", "HEAD"]);
    assert_eq!(report["pushed_oid"], head);
    assert_eq!(report["previous_remote_oid"], rewritten.as_str());
    assert_eq!(
        fixture.remote_branch(&branch).as_deref(),
        Some(head.as_str())
    );
    let operations = fixture.session_push_operations();
    let last = operations.last().unwrap();
    assert!(
        last.command_json.contains(&format!(
            "--force-with-lease=refs/heads/{branch}:{rewritten}"
        )),
        "{}",
        last.command_json
    );
}

/// Someone else replaced the remote branch and this session rebuilt on what
/// they pushed, without the remote-tracking ref learning of it. The push
/// lock's read shows the remote at an ancestor of HEAD, so the push is
/// decided again and sent plain instead of leasing against the stale oid.
#[test]
fn a_remote_tip_head_contains_gets_a_plain_push_even_if_this_session_never_pushed_it() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    let first = json(&fixture.push(session, &[]));
    let branch = first["branch"].as_str().unwrap().to_string();

    let theirs = fixture.replace_remote_branch_from_main(&branch);
    // Fetched by path, so `origin/<branch>` still names the first push.
    git(
        &worktree,
        &[
            "fetch",
            "-q",
            fixture.remote.to_str().unwrap(),
            &format!("refs/heads/{branch}"),
        ],
    );
    git(&worktree, &["reset", "-q", "--hard", "FETCH_HEAD"]);
    assert_eq!(git_output(&worktree, &["rev-parse", "HEAD"]), theirs);
    fixture.commit(&worktree, "mine.txt", "mine\n", "feat: build on theirs");

    let report = json(&fixture.push(session, &[]));
    let head = git_output(&worktree, &["rev-parse", "HEAD"]);
    assert_eq!(report["pushed_oid"], head);
    assert_eq!(report["previous_remote_oid"], theirs.as_str());
    assert_eq!(
        fixture.remote_branch(&branch).as_deref(),
        Some(head.as_str())
    );
    let operations = fixture.session_push_operations();
    let statuses = operations
        .iter()
        .map(|operation| operation.status.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        statuses,
        ["succeeded", "failed", "succeeded"],
        "{operations:?}"
    );
    assert_eq!(operations[1].exit_code, None, "{operations:?}");
    assert!(
        !operations[2].command_json.contains("--force-with-lease"),
        "{}",
        operations[2].command_json
    );
}

/// A commit this session sent to some other ref says nothing about what it
/// may replace on its own branch.
#[test]
fn a_tip_this_session_pushed_to_another_ref_is_not_leased() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    let first = json(&fixture.push(session, &[]));
    let branch = first["branch"].as_str().unwrap().to_string();
    fixture.commit(&worktree, "second.txt", "two\n", "feat: second step");
    let sent = git_output(&worktree, &["rev-parse", "HEAD"]);
    let id = session.to_string();
    let elsewhere = fixture.run(&[
        "advanced",
        "git",
        "--session",
        &id,
        "--repo",
        "acme/project",
        "--effect",
        "write",
        "--reason",
        "publish under another name",
        "--",
        "push",
        "origin",
        &format!("{sent}:refs/heads/elsewhere"),
    ]);
    assert!(elsewhere.status.success(), "{}", stderr(&elsewhere));
    git(&worktree, &["commit", "--amend", "-qm", "feat: rewritten"]);
    git(
        &fixture.remote,
        &["update-ref", &format!("refs/heads/{branch}"), &sent],
    );

    let refused = fixture.push(session, &[]);

    assert_eq!(
        fixture.remote_branch(&branch).as_deref(),
        Some(sent.as_str()),
        "the remote session branch is not replaced"
    );
    assert_eq!(refused.status.code(), Some(3), "{}", stderr(&refused));
    let message = json_error::message(&refused);
    assert!(
        message.contains(&format!("origin/{branch} is at {sent}"))
            && message.contains("this session did not push"),
        "{message}"
    );
}

/// A push whose result cannot be read back is not an ordinary failure: the
/// refusal names the operation and how to settle it, so it is not retried.
#[test]
fn a_push_of_unknown_outcome_is_refused_with_its_recovery() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, _) = fixture.session_with_commit();
    // The connection drops after the remote has listed its refs, so the
    // write may have been sent, and stays down for the read back.
    std::fs::write(
        fixture.bin.join("ssh"),
        r#"#!/bin/sh
case "$*" in
  *git-upload-pack*)
    [ -e "$AETHYME_TEST_GIT_REMOTE/lost" ] && exit 1
    exec git-upload-pack "$AETHYME_TEST_GIT_REMOTE" ;;
  *git-receive-pack*)
    : > "$AETHYME_TEST_GIT_REMOTE/lost"
    git-receive-pack "$AETHYME_TEST_GIT_REMOTE" </dev/null
    exec 1>&-
    cat >/dev/null
    exit 1 ;;
esac
exit 64
"#,
    )
    .unwrap();

    let refused = fixture.push(session, &[]);

    let operations = fixture.session_push_operations();
    let operation = operations.last().expect("the push is journaled");
    assert_eq!(
        operation.status,
        aethyme_broker::OperationStatus::OutcomeUnknown,
        "{}",
        stderr(&refused)
    );
    let message = json_error::message(&refused);
    for outcome in ["succeeded", "failed"] {
        assert!(
            message.contains(&format!(
                "operations reconcile --operation {} --outcome {outcome}",
                operation.id
            )),
            "an unknown push names its recovery: {message}"
        );
    }
}

/// A remote tip the session branch does not contain and this session never
/// pushed, already known from a fetch, is refused before anything is
/// journaled or sent, with the commands that resolve it.
#[test]
fn a_foreign_remote_tip_is_refused_before_git_runs() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    let first = json(&fixture.push(session, &[]));
    let branch = first["branch"].as_str().unwrap().to_string();

    let outsider = fixture.storage.owner_path().join("outsider");
    git(
        fixture.storage.owner_path(),
        &[
            "clone",
            "-q",
            fixture.remote.to_str().unwrap(),
            outsider.to_str().unwrap(),
        ],
    );
    git(&outsider, &["checkout", "-q", &branch]);
    fixture.commit(&outsider, "theirs.txt", "theirs\n", "someone else's work");
    git(&outsider, &["push", "-q", "origin", &branch]);
    let theirs = git_output(&outsider, &["rev-parse", "HEAD"]);
    fixture.git_env(&["fetch", "-q", "origin"]);
    fixture.commit(&worktree, "second.txt", "two\n", "feat: second step");
    let journaled_before = fixture.session_push_operations().len();

    let refused = fixture.push(session, &[]);
    assert_eq!(refused.status.code(), Some(3), "{}", stderr(&refused));
    let message = json_error::message(&refused);
    assert!(
        message.contains(&format!("origin/{branch} is at {theirs}"))
            && message.contains("this session did not push"),
        "{message}"
    );
    assert!(
        message.contains(&format!(
            "`git fetch origin {branch} && git log HEAD..{theirs}`"
        )) && message.contains(&format!(
            "`git fetch origin {branch} && git merge {theirs}`, then \
             `aethyme broker push --session {session}`"
        )) && !message.contains("broker sync"),
        "{message}"
    );
    assert_eq!(
        fixture.remote_branch(&branch).as_deref(),
        Some(theirs.as_str())
    );
    assert_eq!(fixture.session_push_operations().len(), journaled_before);

    // Following the message: fetch and merge the tip in the session
    // worktree, after which it is an ancestor of HEAD and the push is plain.
    let fetch = Command::new("git")
        .args(["fetch", "-q", "origin", &branch])
        .current_dir(&worktree)
        .env("AETHYME_TEST_GIT_REMOTE", &fixture.remote)
        .output()
        .unwrap();
    assert!(fetch.status.success(), "{}", stderr(&fetch));
    git(&worktree, &["merge", "-q", "--no-edit", &theirs]);
    let report = json(&fixture.push(session, &[]));
    let head = git_output(&worktree, &["rev-parse", "HEAD"]);
    assert_eq!(report["pushed_oid"], head);
    assert_eq!(report["previous_remote_oid"], theirs.as_str());
    assert_eq!(
        fixture.remote_branch(&branch).as_deref(),
        Some(head.as_str())
    );
    let operations = fixture.session_push_operations();
    assert_eq!(operations.len(), journaled_before + 1);
    let last = operations.last().unwrap();
    assert_eq!(last.status.as_str(), "succeeded");
    assert!(
        !last.command_json.contains("--force-with-lease"),
        "{}",
        last.command_json
    );
}

#[test]
fn a_closed_session_cannot_push() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, _) = fixture.session_with_commit();
    let branch = fixture.broker().store().session(session).unwrap().branch;
    // Under the push lane an unpushed session only closes on the record.
    let closed = fixture.run(&[
        "finish",
        "close",
        "--session",
        &session.to_string(),
        "--abandon",
        "--reason",
        "testing that a closed session cannot push",
    ]);
    assert!(closed.status.success(), "{}", stderr(&closed));

    let refused = fixture.push(session, &[]);
    assert!(!refused.status.success());
    assert!(
        json_error::message(&refused).contains("closed"),
        "{}",
        json_error::message(&refused)
    );
    assert_eq!(fixture.remote_branch(&branch), None);
}

/// `--pr` defaults to draft, and later policy changes leave an existing PR unchanged.
#[test]
fn pr_opens_one_draft_and_then_reuses_it_unchanged() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, _) = fixture.session_with_commit();

    let first = json(&fixture.push(session, &["--pr"]));
    assert_eq!(first["pr"]["number"], 7);
    assert_eq!(first["pr"]["created"], true);
    assert_eq!(first["pr"]["draft"], true);
    let log = fixture.gh_log();
    assert!(log.contains("pr create --draft"), "{log}");
    assert!(log.contains("--base main"), "{log}");
    assert!(log.contains("--title feat: first step"), "{log}");

    fixture.set_pr_open_as_raw("\"ready\"");

    let second = json(&fixture.push(session, &["--pr"]));
    assert_eq!(second["pr"]["created"], false);
    assert_eq!(second["pr"]["draft"], true);
    assert_eq!(fixture.gh_log().matches("pr create").count(), 1);
}

impl Fixture {
    /// List `#5` on the session's branch before anything else, with
    /// `provenance` as GitHub's `isCrossRepository` field.
    fn list_another_pull_request_first(&self, session: i64, provenance: &str) {
        let branch = self.branch_of(session);
        std::fs::write(
            self.storage.owner_path().join("pr-state.others"),
            format!(
                r#"{{"number":5,"url":"https://github.com/acme/project/pull/5","state":"OPEN","headRefName":"{branch}","isDraft":false{provenance}}}"#
            ),
        )
        .unwrap();
    }
}

/// A fork may use our branch name. Its pull request is never adopted: ours is
/// opened beside it, and found again although the fork's is listed first.
#[test]
fn a_forks_pull_request_on_our_branch_name_is_never_taken_as_ours() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, _) = fixture.session_with_commit();
    fixture.list_another_pull_request_first(session, r#","isCrossRepository":true"#);

    let first = json(&fixture.push(session, &["--pr"]));
    assert_eq!(first["pr"]["number"], 7, "{first:#}");
    assert_eq!(first["pr"]["created"], true, "{first:#}");

    let second = json(&fixture.push(session, &["--pr"]));
    assert_eq!(second["pr"]["number"], 7, "{second:#}");
    assert_eq!(second["pr"]["created"], false, "{second:#}");
    assert_eq!(fixture.gh_log().matches("pr create").count(), 1);
}

/// GitHub not saying where a pull request comes from neither makes it ours nor
/// proves ours is absent, so nothing is opened until it answers.
#[test]
fn an_unplaced_pull_request_is_neither_adopted_nor_duplicated() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, _) = fixture.session_with_commit();
    fixture.list_another_pull_request_first(session, "");

    let output = fixture.push(session, &["--pr"]);
    assert!(
        !output.status.success(),
        "an unplaced pull request was taken as an answer: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    // `--json` reports the error on stdout.
    let error = String::from_utf8_lossy(&output.stdout);
    assert!(
        error.contains("did not say whether pull request #5"),
        "{error}"
    );
    assert!(!fixture.gh_log().contains("pr create"));

    // Once GitHub answers, the same command succeeds.
    fixture.list_another_pull_request_first(session, r#","isCrossRepository":true"#);
    let pushed = json(&fixture.push(session, &["--pr"]));
    assert_eq!(pushed["pr"]["number"], 7, "{pushed:#}");
}

#[test]
fn git_pr_audit_never_invokes_jj_in_the_session_checkout() {
    let fixture = Fixture::new();
    fixture.set_config_raw("[delivery]\npush_session_branches = true\n[vcs]\nbackend = \"git\"\n");
    let (session, worktree) = fixture.session_with_commit();
    std::fs::create_dir(worktree.join(".jj")).unwrap();
    write_executable(
        &fixture.bin.join("jj"),
        "#!/bin/sh\ntouch \"$PWD/.jj/invoked\"\nprintf 'unexpected-change-id\\n'\n",
    );

    let pushed = json(&fixture.push(session, &["--pr"]));

    assert_eq!(pushed["pr"]["number"], 7);
    assert!(!worktree.join(".jj/invoked").exists());
    let events =
        std::fs::read_to_string(fixture.repo.join(".aethyme/telemetry/events.jsonl")).unwrap();
    let audit = events
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|event| event["session_id"] == session && event["stage"] == "pr_push")
        .expect("audit event for the pushed PR");
    assert_eq!(audit["outcome"], "ok");
    assert!(audit["jj_change_id"].is_null());
}

#[test]
fn pr_opens_ready_when_trusted_default_branch_requests_it() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    fixture.set_pr_open_as_raw("\"ready\"");
    let (session, worktree) = fixture.session_with_commit();
    std::fs::write(
        worktree.join(".aethyme/config.toml"),
        "[delivery]\npush_session_branches = true\n[broker.pr]\nopen_as = \"draft\"\n",
    )
    .unwrap();

    let id = session.to_string();
    let output = fixture.run(&["push", "--session", &id, "--pr"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Opened ready pull request #7"), "{stdout}");
    let log = fixture.gh_log();
    assert!(log.contains("pr create --head"), "{log}");
    assert!(!log.contains("pr create --draft"), "{log}");
}

#[test]
fn malformed_pr_policy_refuses_before_pushing_the_session_branch() {
    for config in [
        "broker = false\n[delivery]\npush_session_branches = true\n",
        "[delivery]\npush_session_branches = true\n[broker.pr]\nother = true\n",
        "[delivery]\npush_session_branches = true\n[broker.pr]\nopen_as = true\n",
        "[delivery]\npush_session_branches = true\n[broker.pr]\nwatch_on_start = \"true\"\n",
    ] {
        let fixture = Fixture::new();
        fixture.set_config_raw(config);
        let (session, _) = fixture.session_with_commit();
        let branch = fixture.broker().store().session(session).unwrap().branch;

        let refused = fixture.push(session, &["--pr"]);
        assert!(!refused.status.success(), "accepted config: {config}");
        assert_eq!(fixture.remote_branch(&branch), None, "config: {config}");
        assert!(fixture.gh_log().is_empty(), "config: {config}");
    }
}

#[test]
fn invalid_pr_open_as_refuses_before_pushing_the_session_branch() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    fixture.set_pr_open_as_raw("\"soon\"");
    let (session, _) = fixture.session_with_commit();
    let branch = fixture.broker().store().session(session).unwrap().branch;

    let refused = fixture.push(session, &["--pr"]);
    assert!(!refused.status.success());
    assert!(
        json_error::message(&refused).contains("open_as must be \"draft\" or \"ready\""),
        "{}",
        json_error::message(&refused)
    );
    assert_eq!(fixture.remote_branch(&branch), None);
    assert!(fixture.gh_log().is_empty());
}

const FIFTY_LINES_COUNT: usize = 50;
fn fifty_lines() -> String {
    "x\n".repeat(FIFTY_LINES_COUNT)
}

impl Fixture {
    fn set_pr_size(&self, level: Option<&str>) {
        let level = level.map_or(String::new(), |level| format!(", level = \"{level}\""));
        self.set_config_raw(&format!(
            "[delivery]\npush_session_branches = true\n[review]\n\
             pr_size = {{ max_files = 5, max_changed_lines = 45{level} }}\n"
        ));
    }

    fn branch_of(&self, session: i64) -> String {
        self.broker().store().session(session).unwrap().branch
    }
}

/// TypeScript with `count` top-level functions.
fn ts_functions(count: usize) -> String {
    (0..count)
        .map(|index| format!("export function f{index}() {{\n  return {index};\n}}\n"))
        .collect()
}

impl Fixture {
    /// Commit `file` on the default branch and publish it, so sessions
    /// started afterwards measure against it.
    fn land_on_main(&self, file: &str, body: &str) {
        let path = self.repo.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        self.commit(&self.repo, file, body, "land on main");
        self.git_env(&["push", "-q", "origin", "main"]);
        self.git_env(&["fetch", "-q", "origin"]);
    }
}

#[test]
fn file_rules_refuse_a_new_file_over_the_function_limit_by_default_and_push_nothing() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    std::fs::create_dir_all(worktree.join("src")).unwrap();
    fixture.commit(&worktree, "src/five.ts", &ts_functions(5), "feat: five");
    // Excluded and unsupported files never count.
    std::fs::create_dir_all(worktree.join("src/__tests__")).unwrap();
    fixture.commit(
        &worktree,
        "src/__tests__/many.ts",
        &ts_functions(9),
        "test: many",
    );
    fixture.commit(&worktree, "src/many.d.ts", &ts_functions(9), "feat: types");
    let branch = fixture.branch_of(session);

    let refused = fixture.push(session, &[]);

    assert!(!refused.status.success());
    let message = json_error::message(&refused);
    assert!(
        message.contains("src/five.ts: new file, 5 functions (limit 4)"),
        "{message}"
    );
    assert!(!message.contains("many"), "{message}");
    assert!(message.contains("[review.file_rules]"), "{message}");
    assert!(message.contains("Nothing was pushed"), "{message}");
    assert_eq!(fixture.remote_branch(&branch), None, "{message}");

    // `broker submit` refuses the same change before any gate runs.
    let id = session.to_string();
    let submitted = fixture.run(&["submit", "--session", &id, "--json"]);
    assert!(!submitted.status.success(), "{}", stderr(&submitted));
    let report: serde_json::Value = serde_json::from_slice(&submitted.stdout).unwrap();
    assert_eq!(report["submitted"], false, "{report}");
    assert_eq!(report["file_rules"]["blocked"], true, "{report}");
    assert_eq!(report["file_rules"]["findings"][0]["path"], "src/five.ts");
    assert_eq!(
        report["file_rules"]["findings"][0]["base"],
        serde_json::Value::Null
    );
}

#[test]
fn file_rules_refuse_growth_of_an_existing_file_past_the_limit() {
    for (base, head) in [(5, 6), (4, 5)] {
        let fixture = Fixture::new();
        fixture.authorize(true);
        fixture.land_on_main("src/grow.ts", &ts_functions(base));
        let (session, worktree) = fixture.session_with_commit();
        fixture.commit(&worktree, "src/grow.ts", &ts_functions(head), "feat: grow");

        let refused = fixture.push(session, &[]);

        assert!(!refused.status.success(), "{base} -> {head}");
        let message = json_error::message(&refused);
        assert!(
            message.contains(&format!(
                "src/grow.ts: {base} -> {head} functions (limit 4)"
            )),
            "{message}"
        );
    }
}

#[test]
fn file_rules_pass_a_grandfathered_or_shrinking_file_and_warn_on_partial_and_long_ones() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    fixture.land_on_main("src/legacy.ts", &ts_functions(6));
    fixture.land_on_main("src/shrink.ts", &ts_functions(6));
    let (session, worktree) = fixture.session_with_commit();
    // Same six functions, different bodies: changed but not grown.
    fixture.commit(
        &worktree,
        "src/legacy.ts",
        &ts_functions(6).replace("return", "return -"),
        "fix: legacy",
    );
    fixture.commit(
        &worktree,
        "src/shrink.ts",
        &ts_functions(5),
        "refactor: shrink",
    );
    // tree-sitter-typescript 0.23 rejects this valid TypeScript 5 export.
    fixture.commit(
        &worktree,
        "src/partial.ts",
        &format!("export type * from './types';\n{}", ts_functions(5)),
        "feat: partial",
    );
    fixture.commit(
        &worktree,
        "src/long.ts",
        &format!(
            "export function long() {{\n{}}}\n",
            "  call();\n".repeat(420)
        ),
        "feat: long",
    );
    let branch = fixture.branch_of(session);

    let report = json(&fixture.push(session, &[]));

    assert!(fixture.remote_branch(&branch).is_some(), "{report}");
    let rules = &report["file_rules"];
    assert_eq!(rules["blocked"], false, "{report}");
    assert_eq!(rules["max_functions"], 4, "{report}");
    assert_eq!(rules["functions_level"], "error", "{report}");
    assert_eq!(rules["files_partial"], 1, "{report}");
    let findings = rules["findings"].as_array().unwrap();
    let find = |path: &str| {
        findings
            .iter()
            .find(|finding| finding["path"] == path)
            .cloned()
    };
    assert!(find("src/legacy.ts").is_none(), "{report}");
    assert!(find("src/shrink.ts").is_none(), "{report}");
    let partial = find("src/partial.ts").expect("partial warning");
    assert_eq!(partial["severity"], "warning", "{report}");
    assert_eq!(partial["partial"], true, "{report}");
    let long = find("src/long.ts").expect("long warning");
    assert_eq!(long["rule"], "lines", "{report}");
    assert_eq!(long["severity"], "warning", "{report}");

    fixture.commit(
        &worktree,
        "src/note.ts",
        "export const n = 1;\n",
        "feat: note",
    );
    let id = session.to_string();
    let output = fixture.run(&["push", "--session", &id]);
    assert!(output.status.success(), "{}", stderr(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("could not be fully parsed"), "{stdout}");
    assert!(
        stdout.contains("src/long.ts has 422 code lines"),
        "{stdout}"
    );
}

#[test]
fn file_rules_off_pushes_any_file_and_a_bad_table_warns_without_refusing() {
    let fixture = Fixture::new();
    fixture.set_config_raw(
        "[delivery]\npush_session_branches = true\n[review.file_rules]\n\
         functions_level = \"off\"\nlines_level = \"off\"\n",
    );
    let (session, worktree) = fixture.session_with_commit();
    fixture.commit(&worktree, "nine.ts", &ts_functions(9), "feat: nine");
    let report = json(&fixture.push(session, &[]));
    assert!(report.get("file_rules").is_none(), "{report}");
    assert!(fixture.remote_branch(&fixture.branch_of(session)).is_some());

    let fixture = Fixture::new();
    fixture.set_config_raw(
        "[delivery]\npush_session_branches = true\n[review.file_rules]\nmax_function = 4\n",
    );
    let (session, worktree) = fixture.session_with_commit();
    // The bad table falls back to the defaults, which still block a real
    // violation...
    fixture.commit(&worktree, "five.ts", &ts_functions(5), "feat: five");
    let refused = fixture.push(session, &[]);
    assert!(!refused.status.success());
    // ...but the table itself never refuses: the fix must be pushable.
    git(&worktree, &["reset", "-q", "--hard", "HEAD~1"]);
    let report = json(&fixture.push(session, &[]));
    let notices = report["file_rules"]["notices"].to_string();
    assert!(notices.contains("invalid [review.file_rules]"), "{report}");
    assert!(notices.contains("max_function"), "{report}");
    assert!(fixture.remote_branch(&fixture.branch_of(session)).is_some());
}

#[test]
fn file_rules_fail_open_when_the_change_cannot_be_measured() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    let branch = fixture.branch_of(session);
    // No merge base with the default branch: nothing to measure against.
    git(&worktree, &["checkout", "-q", "--orphan", "unrelated"]);
    git(&worktree, &["rm", "-rfq", "."]);
    fixture.commit(&worktree, "nine.ts", &ts_functions(9), "feat: unrelated");
    git(&worktree, &["checkout", "-q", "-B", &branch]);

    let report = json(&fixture.push(session, &[]));

    assert_eq!(report["file_rules"]["measured"], false, "{report}");
    assert_eq!(report["file_rules"]["blocked"], false, "{report}");
    assert!(
        report["file_rules"]["notices"][0]
            .as_str()
            .unwrap()
            .contains("not enforced"),
        "{report}"
    );
    assert!(fixture.remote_branch(&branch).is_some(), "{report}");
}

#[test]
fn file_rules_keep_the_base_of_a_moved_file_and_skip_huge_ones() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    fixture.land_on_main("src/old/legacy.ts", &ts_functions(6));
    let (session, worktree) = fixture.session_with_commit();
    std::fs::create_dir_all(worktree.join("lib")).unwrap();
    git(&worktree, &["mv", "src/old/legacy.ts", "lib/legacy.ts"]);
    fixture.commit(
        &worktree,
        "lib/legacy.ts",
        // Every body rewritten: about 40% similar, below Git's default 50%
        // rename threshold but above the rule's 30%.
        &(0..6)
            .map(|index| {
                format!("export function f{index}() {{\n  return compute({index}) + offset;\n}}\n")
            })
            .collect::<String>(),
        "refactor: move legacy",
    );
    // Over 1 MiB: reported, not measured, never blocking.
    fixture.commit(
        &worktree,
        "lib/huge.js",
        &format!("{}{}", ts_functions(9), "// pad\n".repeat(160_000)),
        "feat: huge",
    );

    let report = json(&fixture.push(session, &[]));

    let rules = &report["file_rules"];
    assert_eq!(rules["blocked"], false, "{report}");
    assert!(
        rules["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|finding| finding["path"] != "lib/legacy.ts"),
        "a moved grandfathered file is not new: {report}"
    );
    assert!(
        rules["notices"]
            .to_string()
            .contains("lib/huge.js is over 1 MiB"),
        "{report}"
    );
}

#[test]
fn file_rules_do_not_charge_a_stacked_parents_files_to_the_child() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (parent, parent_worktree) = fixture.session_with_commit();
    std::fs::create_dir_all(parent_worktree.join("src")).unwrap();
    fixture.commit(
        &parent_worktree,
        "src/parent.ts",
        &ts_functions(5),
        "feat: parent",
    );
    // The parent publishes past the rule; its own push is not under test.
    let published = fixture.advanced_push(parent, &parent_worktree);
    assert!(published.status.success(), "{}", stderr(&published));
    fixture.git_env(&["fetch", "-q", "origin"]);
    let started = json(&fixture.run(&[
        "start",
        "--task",
        "child",
        "--short-name",
        "child",
        "--stack-on",
        &parent.to_string(),
        "--json",
    ]));
    let child = started["id"].as_i64().unwrap();
    let worktree = PathBuf::from(started["worktree_path"].as_str().unwrap());
    fixture.commit(
        &worktree,
        "child.ts",
        "export const c = 1;\n",
        "feat: child",
    );

    let report = json(&fixture.push(child, &[]));

    assert_eq!(report["file_rules"]["blocked"], false, "{report}");
    assert_eq!(report["file_rules"]["files_checked"], 1, "{report}");
}

#[test]
fn pr_size_error_mode_refuses_an_oversized_change_and_pushes_nothing() {
    let fixture = Fixture::new();
    fixture.set_pr_size(Some("error"));
    let (session, worktree) = fixture.session_with_commit();
    fixture.commit(&worktree, "big.txt", &fifty_lines(), "feat: too big");
    let branch = fixture.branch_of(session);

    let refused = fixture.push(session, &["--pr"]);

    assert!(!refused.status.success());
    let message = json_error::message(&refused);
    assert!(
        message.contains("exceeds the [review] pr_size error limit"),
        "{message}"
    );
    assert!(message.contains("Nothing was pushed"), "{message}");
    assert_eq!(fixture.remote_branch(&branch), None, "{message}");
    assert!(fixture.gh_log().is_empty());
}

#[test]
fn pr_size_error_mode_pushes_a_change_within_the_limits() {
    let fixture = Fixture::new();
    fixture.set_pr_size(Some("error"));
    let (session, _) = fixture.session_with_commit();
    let branch = fixture.branch_of(session);

    let report = json(&fixture.push(session, &["--pr"]));

    assert_eq!(report["pr"]["number"], 7, "{report}");
    assert!(fixture.remote_branch(&branch).is_some());
    assert_eq!(report["pr_size"]["level"], "error", "{report}");
    assert_eq!(report["pr_size"]["over_threshold"], false, "{report}");
}

#[test]
fn pr_size_error_mode_refuses_a_change_it_cannot_measure() {
    let fixture = Fixture::new();
    fixture.set_pr_size(Some("error"));
    let (session, worktree) = fixture.session_with_commit();
    let branch = fixture.branch_of(session);
    // A branch with no merge base against the default branch has no
    // `base...head` diff to measure.
    git(&worktree, &["checkout", "-q", "--orphan", "unrelated"]);
    git(&worktree, &["rm", "-rfq", "."]);
    fixture.commit(&worktree, "orphan.txt", "x\n", "feat: unrelated history");
    git(&worktree, &["checkout", "-q", "-B", &branch]);

    let refused = fixture.push(session, &["--pr"]);

    assert!(!refused.status.success(), "{}", stderr(&refused));
    let message = json_error::message(&refused);
    assert!(
        message.contains("could not measure [review] pr_size"),
        "{message}"
    );
    assert!(message.contains("nothing was pushed"), "{message}");
    assert_eq!(fixture.remote_branch(&branch), None, "{message}");
}

#[test]
fn pr_size_warning_mode_still_pushes_an_oversized_change_and_reports_it() {
    for level in [Some("warning"), None] {
        let fixture = Fixture::new();
        fixture.set_pr_size(level);
        let (session, worktree) = fixture.session_with_commit();
        fixture.commit(&worktree, "big.txt", &fifty_lines(), "feat: too big");
        let branch = fixture.branch_of(session);

        let report = json(&fixture.push(session, &["--pr"]));

        assert!(fixture.remote_branch(&branch).is_some(), "{level:?}");
        assert_eq!(report["pr_size"]["level"], "warning", "{report}");
        assert_eq!(report["pr_size"]["over_threshold"], true, "{report}");

        let text_fixture = Fixture::new();
        text_fixture.set_pr_size(level);
        let (session, worktree) = text_fixture.session_with_commit();
        text_fixture.commit(&worktree, "big.txt", &fifty_lines(), "feat: too big");
        let id = session.to_string();
        let output = text_fixture.run(&["push", "--session", &id, "--pr"]);
        assert!(output.status.success(), "{}", stderr(&output));
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("Warning: this change is large"), "{stdout}");
    }
}

#[test]
fn pr_size_off_mode_prints_no_warning_but_keeps_the_large_finding() {
    let fixture = Fixture::new();
    fixture.set_pr_size(Some("off"));
    let (session, worktree) = fixture.session_with_commit();
    fixture.commit(&worktree, "big.txt", &fifty_lines(), "feat: too big");
    let id = session.to_string();

    let output = fixture.run(&["push", "--session", &id, "--pr"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("Warning: this change is large"),
        "{stdout}"
    );

    let report = json(&fixture.push(session, &["--pr"]));
    assert_eq!(report["pr_size"]["level"], "off", "{report}");
    assert_eq!(report["pr_size"]["over_threshold"], true, "{report}");
}

#[test]
fn a_malformed_review_table_refuses_pr_push_naming_the_file_and_pushing_nothing() {
    for pr_size in [
        "{ max_files = 5 }",
        "{ max_files = 5, max_changed_lines = 45, level = \"fatal\" }",
    ] {
        let fixture = Fixture::new();
        fixture.set_config_raw(&format!(
            "[delivery]\npush_session_branches = true\n[review]\npr_size = {pr_size}\n"
        ));
        let (session, _) = fixture.session_with_commit();
        let branch = fixture.branch_of(session);

        let refused = fixture.push(session, &["--pr"]);

        assert!(!refused.status.success(), "accepted: {pr_size}");
        let message = json_error::message(&refused);
        assert!(message.contains(".aethyme/config.toml"), "{message}");
        assert!(message.contains("nothing was pushed"), "{message}");
        assert_eq!(fixture.remote_branch(&branch), None, "{pr_size}");
        assert!(fixture.gh_log().is_empty(), "{pr_size}");
    }
}

impl Fixture {
    fn set_boundaries(&self, level: Option<&str>) {
        let level = level.map_or(String::new(), |level| format!("level = \"{level}\"\n"));
        self.set_config_raw(&format!(
            "[delivery]\npush_session_branches = true\n[review.boundaries]\n{level}\
             groups = {{ backend = [\"backend/**\"], frontend = [\"frontend/**\"], \
             docs = [\"docs/**\"] }}\n\
             shared = [\"contracts/**\"]\nallow = [[\"backend\", \"docs\"]]\n\
             exempt_labels = [\"aethyme/boundary-exempt\"]\n"
        ));
    }

    fn commit_nested(&self, worktree: &Path, file: &str, message: &str) {
        let path = worktree.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        self.commit(worktree, file, "x\n", message);
    }
}

#[test]
fn boundary_error_mode_refuses_a_crossing_and_pushes_nothing() {
    let fixture = Fixture::new();
    fixture.set_boundaries(Some("error"));
    let (session, worktree) = fixture.session_with_commit();
    fixture.commit_nested(&worktree, "backend/a.rs", "feat: backend");
    fixture.commit_nested(&worktree, "frontend/b.ts", "feat: frontend");
    let branch = fixture.branch_of(session);

    let refused = fixture.push(session, &["--pr"]);

    assert!(!refused.status.success());
    let message = json_error::message(&refused);
    for needle in [
        "crosses a [review.boundaries] boundary",
        "backend and frontend",
        "backend/a.rs",
        "frontend/b.ts",
        "--stack-on",
        "Boundary-Exempt:",
        "aethyme/boundary-exempt",
        "Nothing was pushed",
    ] {
        assert!(message.contains(needle), "{needle}: {message}");
    }
    assert_eq!(fixture.remote_branch(&branch), None, "{message}");
    // The CI check reaches the same verdict on the same change.
    let verdict = fixture.run(&[
        "advanced",
        "review",
        "boundary-check",
        "--base",
        "origin/main",
        "--head",
        &branch,
        "--json",
    ]);
    assert!(
        !verdict.status.success(),
        "push refused but the check passed"
    );
    let stdout = String::from_utf8_lossy(&verdict.stdout);
    assert!(stdout.contains("\"refused\": true"), "{stdout}");
    assert!(stdout.contains("backend/a.rs"), "{stdout}");
    // The refusal path may read the pull request's labels; it never writes.
    let gh = fixture.gh_log();
    assert!(!gh.contains("create") && !gh.contains("edit"), "{gh}");
}

#[test]
fn boundary_error_mode_pushes_one_group_and_an_allowed_combination() {
    let fixture = Fixture::new();
    fixture.set_boundaries(Some("error"));
    let (session, worktree) = fixture.session_with_commit();
    fixture.commit_nested(&worktree, "backend/a.rs", "feat: backend");
    fixture.commit_nested(&worktree, "docs/a.md", "docs: docs");
    fixture.commit_nested(&worktree, "contracts/api.json", "feat: shared contract");
    let branch = fixture.branch_of(session);

    let report = json(&fixture.push(session, &["--pr"]));

    assert!(fixture.remote_branch(&branch).is_some());
    assert_eq!(report["boundary"]["status"], "allowed", "{report}");
    assert_eq!(
        report["boundary"]["groups_touched"],
        serde_json::json!(["backend", "docs"]),
        "{report}"
    );
}

#[test]
fn boundary_trailer_exempts_a_crossing_and_the_exemption_is_recorded() {
    let fixture = Fixture::new();
    fixture.set_boundaries(Some("error"));
    let (session, worktree) = fixture.session_with_commit();
    fixture.commit_nested(&worktree, "backend/a.rs", "feat: backend");
    fixture.commit_nested(
        &worktree,
        "frontend/b.ts",
        "feat: frontend\n\nBoundary-Exempt: generated client",
    );
    let branch = fixture.branch_of(session);

    let report = json(&fixture.push(session, &["--pr"]));

    assert!(fixture.remote_branch(&branch).is_some());
    assert_eq!(report["boundary"]["status"], "crossed", "{report}");
    assert_eq!(
        report["boundary"]["exemptions"][0],
        serde_json::json!({"source": "trailer", "detail": "generated client"}),
        "{report}"
    );
}

#[test]
fn boundary_warning_mode_pushes_a_crossing_and_reports_it() {
    for level in [Some("warning"), None] {
        let fixture = Fixture::new();
        fixture.set_boundaries(level);
        let (session, worktree) = fixture.session_with_commit();
        fixture.commit_nested(&worktree, "backend/a.rs", "feat: backend");
        fixture.commit_nested(&worktree, "frontend/b.ts", "feat: frontend");
        let branch = fixture.branch_of(session);

        let report = json(&fixture.push(session, &["--pr"]));

        assert!(fixture.remote_branch(&branch).is_some(), "{level:?}");
        assert_eq!(report["boundary"]["status"], "crossed", "{report}");
        assert_eq!(report["boundary"]["level"], "warning", "{report}");

        let text_fixture = Fixture::new();
        text_fixture.set_boundaries(level);
        let (session, worktree) = text_fixture.session_with_commit();
        text_fixture.commit_nested(&worktree, "backend/a.rs", "feat: backend");
        text_fixture.commit_nested(&worktree, "frontend/b.ts", "feat: frontend");
        let id = session.to_string();
        let output = text_fixture.run(&["push", "--session", &id, "--pr"]);
        assert!(output.status.success(), "{}", stderr(&output));
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("Boundary crossed"), "{stdout}");
        assert!(
            stdout.contains("the push was not refused") || stdout.contains("not refused"),
            "{stdout}"
        );
    }
}

impl Fixture {
    /// A published parent that changed `backend/`, with `parent_message` on its
    /// commit, and a child stacked on it. Returns (child id, child worktree).
    fn stacked_child_of_backend_parent(&self, parent_message: &str) -> (i64, PathBuf) {
        let (parent, parent_worktree) = self.session_with_commit();
        self.commit_nested(&parent_worktree, "backend/a.rs", parent_message);
        let published = self.push(parent, &[]);
        assert!(published.status.success(), "{}", stderr(&published));
        let started = json(&self.run(&[
            "start",
            "--task",
            "child",
            "--short-name",
            "child",
            "--stack-on",
            &parent.to_string(),
            "--json",
        ]));
        (
            started["id"].as_i64().unwrap(),
            PathBuf::from(started["worktree_path"].as_str().unwrap()),
        )
    }
}

#[test]
fn a_stacked_session_is_measured_against_its_parent_not_the_default_branch() {
    let fixture = Fixture::new();
    fixture.set_boundaries(Some("error"));
    let (child, worktree) = fixture.stacked_child_of_backend_parent("feat: backend");
    fixture.commit_nested(&worktree, "frontend/b.ts", "feat: frontend");
    let branch = fixture.branch_of(child);

    let report = json(&fixture.push(child, &["--pr"]));

    assert!(fixture.remote_branch(&branch).is_some(), "{report}");
    assert_eq!(report["boundary"]["status"], "allowed", "{report}");
    assert_eq!(
        report["boundary"]["groups_touched"],
        serde_json::json!(["frontend"]),
        "the parent's backend change belongs to the parent: {report}"
    );
}

#[test]
fn a_parents_boundary_exempt_trailer_does_not_exempt_the_child() {
    let fixture = Fixture::new();
    fixture.set_boundaries(Some("error"));
    let (child, worktree) = fixture
        .stacked_child_of_backend_parent("feat: backend\n\nBoundary-Exempt: the parent's reason");
    fixture.commit_nested(&worktree, "backend/c.rs", "feat: child backend");
    fixture.commit_nested(&worktree, "frontend/b.ts", "feat: child frontend");
    let branch = fixture.branch_of(child);

    let refused = fixture.push(child, &["--pr"]);

    assert!(!refused.status.success(), "{}", stderr(&refused));
    let message = json_error::message(&refused);
    assert!(
        message.contains("crosses a [review.boundaries] boundary"),
        "{message}"
    );
    assert_eq!(fixture.remote_branch(&branch), None, "{message}");
}

#[test]
fn boundary_off_mode_prints_no_warning() {
    let fixture = Fixture::new();
    fixture.set_boundaries(Some("off"));
    let (session, worktree) = fixture.session_with_commit();
    fixture.commit_nested(&worktree, "backend/a.rs", "feat: backend");
    fixture.commit_nested(&worktree, "frontend/b.ts", "feat: frontend");
    let id = session.to_string();

    let output = fixture.run(&["push", "--session", &id, "--pr"]);

    assert!(output.status.success(), "{}", stderr(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("Boundary crossed"), "{stdout}");
}

#[test]
fn boundary_error_mode_refuses_a_change_it_cannot_measure() {
    let fixture = Fixture::new();
    fixture.set_boundaries(Some("error"));
    let (session, worktree) = fixture.session_with_commit();
    let branch = fixture.branch_of(session);
    git(&worktree, &["checkout", "-q", "--orphan", "unrelated"]);
    git(&worktree, &["rm", "-rfq", "."]);
    fixture.commit(&worktree, "orphan.txt", "x\n", "feat: unrelated history");
    git(&worktree, &["checkout", "-q", "-B", &branch]);

    let refused = fixture.push(session, &["--pr"]);

    assert!(!refused.status.success(), "{}", stderr(&refused));
    let message = json_error::message(&refused);
    assert!(
        message.contains("could not measure [review.boundaries]"),
        "{message}"
    );
    assert_eq!(fixture.remote_branch(&branch), None, "{message}");
}

#[test]
fn a_malformed_boundaries_table_refuses_pr_push_pushing_nothing() {
    for table in [
        "level = \"fatal\"\ngroups = { a = [\"a/**\"] }",
        "groups = { a = [\"a/*.ts\"] }",
        "groups = { a = [\"a/**\"] }\ncolour = \"red\"",
    ] {
        let fixture = Fixture::new();
        fixture.set_config_raw(&format!(
            "[delivery]\npush_session_branches = true\n[review.boundaries]\n{table}\n"
        ));
        let (session, _) = fixture.session_with_commit();
        let branch = fixture.branch_of(session);

        let refused = fixture.push(session, &["--pr"]);

        assert!(!refused.status.success(), "accepted: {table}");
        let message = json_error::message(&refused);
        assert!(message.contains(".aethyme/config.toml"), "{message}");
        assert!(message.contains("nothing was pushed"), "{message}");
        assert_eq!(fixture.remote_branch(&branch), None, "{table}");
    }
}

impl Fixture {
    /// `[review.boundaries]` with `forbid_imports`, a `frontend/old.ts` on main
    /// that already imports `backend/api.ts`.
    fn forbid_imports_repository(&self, level: &str) {
        for (path, body) in [
            ("backend/api.ts", "export const api = 1;\n"),
            (
                "frontend/old.ts",
                "import { api } from '../backend/api';\nexport const old = api;\n",
            ),
        ] {
            std::fs::create_dir_all(self.repo.join(path).parent().unwrap()).unwrap();
            std::fs::write(self.repo.join(path), body).unwrap();
        }
        std::fs::create_dir_all(self.repo.join(".aethyme")).unwrap();
        std::fs::write(
            self.repo.join(".aethyme/config.toml"),
            format!(
                "[delivery]\npush_session_branches = true\n[review.boundaries]\nlevel = \"{level}\"\n\
                 groups = {{ backend = [\"backend/**\"], frontend = [\"frontend/**\"] }}\n\
                 exempt_labels = [\"aethyme/boundary-exempt\"]\n\
                 forbid_imports = [[\"frontend\", \"backend\"]]\n"
            ),
        )
        .unwrap();
        git(&self.repo, &["add", "-A"]);
        git(&self.repo, &["commit", "-qm", "main code and policy"]);
        self.git_env(&["push", "-q", "origin", "main"]);
        self.git_env(&["fetch", "-q", "origin"]);
    }

    /// Build the main import map into `graph`. The map is keyed by the
    /// repository's identity marker, which the first session start writes, so
    /// call this after a session exists.
    fn build_main_graph(&self, graph: &Path) {
        let built = self.run_with_env(
            &["advanced", "main-graph", "build", "--force", "--json"],
            &[("AETHYME_MAIN_GRAPH_DIR", graph.to_str().unwrap())],
        );
        assert!(
            built.status.success(),
            "{}{}",
            stderr(&built),
            String::from_utf8_lossy(&built.stdout)
        );
    }

    fn push_with_graph(&self, session: i64, graph: &Path, extra: &[&str]) -> Output {
        let id = session.to_string();
        let mut args = vec!["push", "--session", id.as_str(), "--json"];
        args.extend_from_slice(extra);
        self.run_with_env(
            &args,
            &[("AETHYME_MAIN_GRAPH_DIR", graph.to_str().unwrap())],
        )
    }
}

#[test]
fn forbidden_import_error_mode_refuses_a_new_import_and_lets_existing_debt_through() {
    let graph = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    fixture.forbid_imports_repository("error");

    // A new frontend-to-backend import: refused, nothing pushed.
    let (session, worktree) = fixture.session_with_commit();
    fixture.build_main_graph(graph.path());
    std::fs::create_dir_all(worktree.join("frontend")).unwrap();
    fixture.commit(
        &worktree,
        "frontend/new.ts",
        "import { api } from '../backend/api';\nexport const n = api;\n",
        "feat: frontend reaches into the backend",
    );
    let branch = fixture.branch_of(session);
    let refused = fixture.push_with_graph(session, graph.path(), &["--pr"]);
    assert!(!refused.status.success(), "{}", stderr(&refused));
    let message = json_error::message(&refused);
    for needle in [
        "forbid_imports",
        "frontend/new.ts (frontend) imports backend/api.ts (backend)",
        "Only imports this change adds",
        "Boundary-Exempt:",
        "Nothing was pushed",
    ] {
        assert!(message.contains(needle), "{needle}: {message}");
    }
    assert_eq!(fixture.remote_branch(&branch), None, "{message}");

    // A trailer exempts it, and the exemption is recorded.
    fixture.commit(
        &worktree,
        "frontend/new.ts",
        "import { api } from '../backend/api';\nexport const n = api + 1;\n",
        "feat: still reaches in\n\nBoundary-Exempt: generated client",
    );
    let report = json(&fixture.push_with_graph(session, graph.path(), &["--pr"]));
    assert!(fixture.remote_branch(&branch).is_some(), "{report}");
    assert_eq!(
        report["boundary_imports"]["status"], "violations",
        "{report}"
    );
    assert_eq!(
        report["boundary_imports"]["exemptions"][0],
        serde_json::json!({"source": "trailer", "detail": "generated client"}),
        "{report}"
    );

    // Debt already on main is not a new import: touching its file is fine.
    let (clean_session, clean_worktree) = fixture.session_with_commit();
    fixture.commit(
        &clean_worktree,
        "frontend/old.ts",
        "import { api } from '../backend/api';\nexport const old = api + 1;\n",
        "fix: touch a file that already imports the backend",
    );
    let clean_branch = fixture.branch_of(clean_session);
    let report = json(&fixture.push_with_graph(clean_session, graph.path(), &["--pr"]));
    assert!(fixture.remote_branch(&clean_branch).is_some(), "{report}");
    assert_eq!(report["boundary_imports"]["status"], "clean", "{report}");
}

#[test]
fn a_stacked_session_is_checked_for_imports_against_its_parent() {
    let graph = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    fixture.forbid_imports_repository("error");
    let (parent, parent_worktree) = fixture.session_with_commit();
    fixture.build_main_graph(graph.path());
    // The parent adds a forbidden import. Publishing it without `--pr` runs no
    // boundary check.
    std::fs::create_dir_all(parent_worktree.join("frontend")).unwrap();
    fixture.commit(
        &parent_worktree,
        "frontend/p.ts",
        "import { api } from '../backend/api';\nexport const p = api;\n",
        "feat: the parent reaches into the backend",
    );
    let published = fixture.push_with_graph(parent, graph.path(), &[]);
    assert!(published.status.success(), "{}", stderr(&published));
    let started = json(&fixture.run(&[
        "start",
        "--task",
        "child",
        "--short-name",
        "child",
        "--stack-on",
        &parent.to_string(),
        "--json",
    ]));
    let child = started["id"].as_i64().unwrap();
    let worktree = PathBuf::from(started["worktree_path"].as_str().unwrap());
    std::fs::create_dir_all(worktree.join("frontend")).unwrap();
    fixture.commit(
        &worktree,
        "frontend/c.ts",
        "export const c = 1;\n",
        "feat: the child adds nothing across",
    );
    let branch = fixture.branch_of(child);

    let report = json(&fixture.push_with_graph(child, graph.path(), &["--pr"]));

    assert!(fixture.remote_branch(&branch).is_some(), "{report}");
    assert_eq!(report["boundary_imports"]["status"], "clean", "{report}");
}

#[test]
fn forbidden_import_with_no_map_warns_and_never_blocks_even_in_error_mode() {
    let graph = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    fixture.forbid_imports_repository("error");
    let (session, worktree) = fixture.session_with_commit();
    std::fs::create_dir_all(worktree.join("frontend")).unwrap();
    fixture.commit(
        &worktree,
        "frontend/new.ts",
        "import { api } from '../backend/api';\nexport const n = api;\n",
        "feat: frontend reaches into the backend",
    );
    let branch = fixture.branch_of(session);

    let report = json(&fixture.push_with_graph(session, graph.path(), &["--pr"]));

    assert!(fixture.remote_branch(&branch).is_some(), "{report}");
    assert_eq!(
        report["boundary_imports"]["status"], "unavailable",
        "{report}"
    );
    assert!(
        report["boundary_imports"]["unavailable_reason"]
            .as_str()
            .unwrap()
            .contains("no main import map"),
        "{report}"
    );
}

#[test]
fn forbidden_import_warning_mode_pushes_and_prints_the_new_import() {
    let graph = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    fixture.forbid_imports_repository("warning");
    let (session, worktree) = fixture.session_with_commit();
    fixture.build_main_graph(graph.path());
    std::fs::create_dir_all(worktree.join("frontend")).unwrap();
    fixture.commit(
        &worktree,
        "frontend/new.ts",
        "import { api } from '../backend/api';\nexport const n = api;\n",
        "feat: frontend reaches into the backend",
    );
    let branch = fixture.branch_of(session);
    let id = session.to_string();

    let output = fixture.run_with_env(
        &["push", "--session", &id, "--pr"],
        &[("AETHYME_MAIN_GRAPH_DIR", graph.path().to_str().unwrap())],
    );

    assert!(output.status.success(), "{}", stderr(&output));
    assert!(fixture.remote_branch(&branch).is_some());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("1 forbidden import(s) added"), "{stdout}");
    assert!(stdout.contains("The push was not refused"), "{stdout}");
}

#[test]
fn boundary_check_fails_on_a_new_forbidden_import_and_reports_existing_debt() {
    let graph = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    fixture.forbid_imports_repository("error");
    let env = [("AETHYME_MAIN_GRAPH_DIR", graph.path().to_str().unwrap())];
    let (session, worktree) = fixture.session_with_commit();
    fixture.build_main_graph(graph.path());
    std::fs::create_dir_all(worktree.join("frontend")).unwrap();
    fixture.commit(
        &worktree,
        "frontend/new.ts",
        "import { api } from '../backend/api';\nexport const n = api;\n",
        "feat: frontend reaches into the backend",
    );
    let branch = fixture.branch_of(session);
    let check = |extra: &[&str]| {
        let mut args = vec![
            "advanced",
            "review",
            "boundary-check",
            "--base",
            "origin/main",
            "--json",
        ];
        args.extend_from_slice(extra);
        fixture.run_with_env(&args, &env)
    };

    // The CI check reaches the verdict the push would.
    let verdict = check(&["--head", &branch]);
    assert!(!verdict.status.success(), "{}", stderr(&verdict));
    let stdout = String::from_utf8_lossy(&verdict.stdout);
    assert!(stdout.contains("\"refused\": true"), "{stdout}");
    assert!(stdout.contains("frontend/new.ts"), "{stdout}");
    assert!(stdout.contains("\"boundary_imports\""), "{stdout}");

    // The debt already on main is listed, never counted as a new import.
    let existing = check(&["--report-existing"]);
    assert!(existing.status.success(), "{}", stderr(&existing));
    let report: serde_json::Value = serde_json::from_slice(&existing.stdout).unwrap();
    assert_eq!(report["existing"]["total"], 1, "{report}");
    assert_eq!(
        report["existing"]["directions"]["frontend -> backend"], 1,
        "{report}"
    );
    assert_eq!(
        report["existing"]["examples"][0]["from"], "frontend/old.ts",
        "{report}"
    );
}

/// A repository with a PR template gets that template, filled from the
/// commit's sections and carrying its contract decision; a CI that skips
/// drafts gets a note saying checks wait for `pr ready`.
#[test]
fn pr_fills_the_repository_template_and_notes_draft_skipping_ci() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    std::fs::create_dir_all(fixture.repo.join(".github/workflows")).unwrap();
    std::fs::write(
        fixture.repo.join(".github/pull_request_template.md"),
        "## Summary\n\n<!-- why -->\n\n## Contract\n\n- [ ] **none** — internal.\n\
         - [ ] **introduce** — new surface.\n\n## Test plan\n\n- [ ] tests\n",
    )
    .unwrap();
    std::fs::write(
        fixture.repo.join(".github/workflows/ci.yml"),
        "on: pull_request\njobs:\n  test:\n    if: github.event.pull_request.draft == false\n",
    )
    .unwrap();
    git(&fixture.repo, &["add", ".github"]);
    git(&fixture.repo, &["commit", "-qm", "template"]);
    fixture.git_env(&["push", "-q", "origin", "main"]);
    let session = fixture
        .broker()
        .start_worktree("tidy the queue", None)
        .unwrap();
    let worktree = PathBuf::from(&session.worktree_path);
    fixture.commit(
        &worktree,
        "feature.txt",
        "one\n",
        "fix(queue): drop stale entries\n\nProblem: stale entries pile up.\n\n\
         Decision: drop them on read.\n\nRationale: reads already scan.\n\n\
         Validation: cargo test queue passes.\n\nContract decision: none",
    );

    let id = session.id.to_string();
    let output = fixture.run(&["push", "--session", id.as_str(), "--pr"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}{}", stderr(&output));
    assert!(stdout.contains("Opened draft pull request #7"), "{stdout}");
    assert!(stdout.contains("CI skips draft pull requests"), "{stdout}");
    let log = fixture.gh_log();
    assert!(log.contains("## Summary"), "{log}");
    assert!(log.contains("**Problem:** stale entries pile up."), "{log}");
    assert!(log.contains("- [x] **none** — internal."), "{log}");
    assert!(log.contains("Contract decision: none"), "{log}");
    assert!(log.contains("cargo test queue passes."), "{log}");
}

#[test]
fn a_pull_request_the_push_opens_gets_its_opening_recorded() {
    // PR monitoring is off by default, so a watch poll is not something to
    // rely on for the opening instant: the push that opened the pull request
    // records it, and a later push that only finds it does not move it.
    fn epoch_ms() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    }
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, _) = fixture.session_with_commit();

    let before = epoch_ms();
    json(&fixture.push(session, &["--pr"]));
    let after = epoch_ms();

    let milestones = fixture.broker().store().pull_request_milestones().unwrap();
    let opened = milestones
        .iter()
        .find(|(_, number, _, _)| *number == 7)
        .and_then(|(_, _, opened_at, _)| *opened_at)
        .expect("the opened pull request has a recorded opening");
    assert!(
        (before..=after).contains(&opened),
        "{before} <= {opened} <= {after}"
    );

    json(&fixture.push(session, &["--pr"]));
    let again = fixture.broker().store().pull_request_milestones().unwrap();
    assert_eq!(again.len(), 1);
    assert_eq!(
        again[0].2,
        Some(opened),
        "finding the pull request does not re-open it"
    );
}

/// `push --plan` reads the remote once and describes the push, pushing
/// nothing; the push it describes then reports what the lock's read saw and
/// exactly which refs it sent.
#[test]
fn a_push_plan_describes_the_push_and_pushes_nothing() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    let head = git_output(&worktree, &["rev-parse", "HEAD"]);

    let plan = json(&fixture.push(session, &["--plan"]));
    let branch = plan["branch"].as_str().unwrap().to_string();
    let destination = format!("refs/heads/{branch}");
    assert_eq!(plan["mode"], "fast_forward", "{plan}");
    assert_eq!(plan["pushed"], false);
    assert_eq!(plan["remote"], "origin");
    assert_eq!(plan["destination_ref"], destination.as_str());
    assert_eq!(plan["proposed_sha"], head.as_str());
    assert_eq!(plan["remote_observed"], true, "{plan}");
    assert_eq!(plan["remote_sha_observed"], serde_json::Value::Null);
    assert_eq!(plan["remote_sha_last_known"], serde_json::Value::Null);
    assert_eq!(plan["commits_to_push"], 1);
    assert_eq!(
        plan["command"],
        format!("aethyme broker push --session {session}")
    );
    assert_eq!(fixture.remote_branch(&branch), None, "a plan never pushes");
    assert!(fixture.session_push_operations().is_empty());

    let pushed = json(&fixture.push(session, &[]));
    assert_eq!(pushed["pre_push_remote_observed"], true, "{pushed}");
    assert_eq!(pushed["pre_push_remote_oid"], serde_json::Value::Null);
    assert_eq!(
        pushed["pushed_refs"],
        serde_json::json!([{"destination_ref": destination, "proposed_sha": head}])
    );

    let up_to_date = json(&fixture.push(session, &["--plan"]));
    assert_eq!(up_to_date["mode"], "up_to_date", "{up_to_date}");
    assert_eq!(up_to_date["remote_sha_observed"], head.as_str());
    assert_eq!(up_to_date["remote_sha_last_known"], head.as_str());
    assert_eq!(up_to_date["remote_sha_recorded"], head.as_str());

    git(&worktree, &["commit", "--amend", "-qm", "feat: reworded"]);
    let lease = json(&fixture.push(session, &["--plan", "--json"]));
    assert_eq!(lease["mode"], "lease", "{lease}");
    assert_eq!(lease["lease_expected_sha"], head.as_str());
    assert_eq!(
        fixture.remote_branch(&branch).as_deref(),
        Some(head.as_str()),
        "the plan left the remote where the push put it"
    );

    let text = fixture.run(&["push", "--session", &session.to_string(), "--plan"]);
    assert!(text.status.success(), "{}", stderr(&text));
    let text = String::from_utf8_lossy(&text.stdout);
    assert!(text.contains("nothing pushed"), "{text}");
    assert!(text.contains("mode: lease"), "{text}");
}

/// A plan reports a push the repository would refuse instead of failing.
#[test]
fn a_push_plan_reports_a_refusal_without_pushing() {
    let fixture = Fixture::new();
    let (session, _) = fixture.session_with_commit();
    let plan = json(&fixture.push(session, &["--plan"]));
    assert_eq!(plan["mode"], "would_refuse", "{plan}");
    assert!(
        plan["refusal"]
            .as_str()
            .unwrap()
            .contains("delivery.push_session_branches"),
        "{plan}"
    );
    assert_eq!(plan["pushed"], false);
    let refused = fixture.push(session, &["--plan", "--pr"]);
    assert!(!refused.status.success());
}

#[test]
fn push_state_counts_commits_no_remote_holds() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    fixture.commit(&worktree, "second.txt", "two\n", "feat: second step");

    let broker = fixture.broker();
    let before = broker.session_push_state(session).unwrap();
    assert_eq!(before.unpushed_commits, 2);
    assert!(before.oldest_unpushed_at_ms.is_some());
    assert_eq!(before.remote_oid, None);

    json(&fixture.push(session, &[]));
    fixture.commit(&worktree, "third.txt", "three\n", "feat: third step");
    let after = broker.session_push_state(session).unwrap();
    assert_eq!(after.unpushed_commits, 1);
    assert_eq!(
        after.head_oid,
        git_output(&worktree, &["rev-parse", "HEAD"])
    );
}

#[test]
fn broker_and_advanced_git_push_use_session_hooks_and_caller_path() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    write_executable(
        &fixture.bin.join("hook-only-tool"),
        "#!/bin/sh\nprintf 'session hook ran\\n' >> \"$AETHYME_TEST_HOOK_LOG\"\n",
    );
    fixture.install_relative_pre_push_hook(
        &fixture.repo,
        "#!/bin/sh\nprintf 'main checkout hook selected\\n' >&2\nexit 1\n",
    );
    fixture.install_relative_pre_push_hook(&worktree, "#!/bin/sh\nhook-only-tool\n");
    fixture.select_relative_hooks_path();

    let broker_push = fixture.push(session, &[]);
    assert!(
        broker_push.status.success(),
        "broker push should use the session checkout and caller PATH: {}",
        stderr(&broker_push)
    );
    let hook_log = fixture.storage.owner_path().join("hook-log");
    let log = std::fs::read_to_string(&hook_log).unwrap();
    assert_eq!(log.lines().collect::<Vec<_>>(), ["session hook ran"]);

    fixture.commit(&worktree, "second.txt", "two\n", "feat: second step");
    let advanced = fixture.advanced_push(session, &worktree);
    assert!(
        advanced.status.success(),
        "advanced git push should use the same session hook and caller PATH: stdout={}; stderr={}",
        String::from_utf8_lossy(&advanced.stdout),
        stderr(&advanced)
    );
    let log = std::fs::read_to_string(hook_log).unwrap();
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        ["session hook ran", "session hook ran"]
    );
}

#[test]
fn both_push_paths_surface_hook_streams_and_missing_path_guidance() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    fixture.install_relative_pre_push_hook(&fixture.repo, "#!/bin/sh\nexit 0\n");
    fixture.install_relative_pre_push_hook(
        &worktree,
        "#!/bin/sh\nprintf 'hook stdout: checks could not start\\n'\nprintf 'env: node: No such file or directory\\n' >&2\nexit 1\n",
    );
    fixture.select_relative_hooks_path();

    let broker_push = fixture.push(session, &[]);
    assert!(!broker_push.status.success());
    let push_error = json_error::message(&broker_push);
    assert!(
        push_error.contains("hook stdout: checks could not start"),
        "{push_error}"
    );
    assert!(
        push_error.contains("env: node: No such file or directory"),
        "{push_error}"
    );
    assert!(
        push_error.contains("Hint: the pre-push hook could not find a required executable"),
        "{push_error}"
    );

    let advanced = fixture.advanced_push(session, &worktree);
    assert!(!advanced.status.success());
    let advanced_output = format!(
        "{}{}",
        String::from_utf8_lossy(&advanced.stdout),
        stderr(&advanced)
    );
    assert!(
        advanced_output.contains("hook stdout: checks could not start"),
        "{advanced_output}"
    );
    assert!(
        advanced_output.contains("env: node: No such file or directory"),
        "{advanced_output}"
    );
    assert!(
        advanced_output.contains("Hint: the pre-push hook could not find a required executable"),
        "{advanced_output}"
    );
    let branch = fixture.broker().store().session(session).unwrap().branch;
    assert_eq!(fixture.remote_branch(&branch), None);
}

#[test]
fn opted_in_pre_push_refusals_show_hook_stderr_and_path_guidance_on_both_pushes() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    fixture.install_relative_pre_push_hook(&fixture.repo, "#!/bin/sh\nexit 0\n");
    fixture.install_relative_pre_push_hook(
        &worktree,
        "#!/bin/sh\nprintf 'env: node: No such file or directory\\n' >&2\nexit 1\n",
    );
    fixture.select_relative_hooks_path();
    fixture.enable_hooks_outside_lock();

    let broker_push = fixture.push(session, &[]);
    assert!(!broker_push.status.success());
    let push_error = json_error::message(&broker_push);
    assert!(
        push_error.contains("env: node: No such file or directory"),
        "{push_error}"
    );
    assert!(
        push_error.contains("Hint: the pre-push hook could not find a required executable"),
        "{push_error}"
    );

    let advanced = fixture.advanced_push(session, &worktree);
    assert!(!advanced.status.success());
    let advanced_error = stderr(&advanced);
    assert!(
        advanced_error.contains("env: node: No such file or directory"),
        "{advanced_error}"
    );
    assert!(
        advanced_error.contains("Hint: the pre-push hook could not find a required executable"),
        "{advanced_error}"
    );
    let branch = fixture.broker().store().session(session).unwrap().branch;
    assert_eq!(fixture.remote_branch(&branch), None);
}

#[path = "common/json_error.rs"]
mod json_error;

#[test]
fn trusted_pr_watch_is_automatic_idempotent_and_preserves_pause() {
    let fixture = Fixture::new();
    fixture.set_config_raw(
        "[delivery]\npush_session_branches = true\n[broker.pr]\nwatch_on_start = true\n",
    );
    let (session, worktree) = fixture.session_with_commit();
    // Session edits cannot disable the committed repository default.
    std::fs::write(
        worktree.join(".aethyme/config.toml"),
        "[delivery]\npush_session_branches = true\n[broker.pr]\nwatch_on_start = false\n",
    )
    .unwrap();
    let first = json(&fixture.push(session, &["--pr"]));
    let id = first["pr_watch_id"].as_i64().expect("automatic watch");
    let mut broker = fixture.broker();
    let watch = broker.pull_request_watch(id).unwrap();
    assert_eq!(watch.session_id, session);
    assert_eq!(watch.pr_number, 7);
    assert_eq!(watch.head_sha, first["pushed_oid"].as_str().unwrap());
    let digest = watch.cursor_digest.clone();
    broker
        .set_pull_request_watch_status(id, aethyme_broker::PullRequestWatchStatus::Paused, 1_000)
        .unwrap();
    drop(broker);

    let second = json(&fixture.push(session, &["--pr"]));
    assert_eq!(second["pr_watch_id"], id);
    let broker = fixture.broker();
    let watch = broker.pull_request_watch(id).unwrap();
    assert_eq!(watch.status, aethyme_broker::PullRequestWatchStatus::Paused);
    assert_eq!(watch.cursor_digest, digest);
    assert_eq!(broker.pull_request_watches(true).unwrap().len(), 1);
    assert_eq!(
        fixture.gh_log().matches("pr view").count(),
        1,
        "repeated pushes must not inspect the provider or reset the watch"
    );
}

#[test]
fn session_policy_cannot_enable_automatic_pr_watch() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    std::fs::write(
        worktree.join(".aethyme/config.toml"),
        "[delivery]\npush_session_branches = true\n[broker.pr]\nwatch_on_start = true\n",
    )
    .unwrap();
    let report = json(&fixture.push(session, &["--pr"]));
    assert!(report.get("pr_watch_id").is_none());
    assert!(report.get("pr_watch_note").is_none());
    assert!(
        fixture
            .broker()
            .pull_request_watches(true)
            .unwrap()
            .is_empty()
    );
    assert!(!fixture.gh_log().contains("pr view"));
}

#[test]
fn watch_observation_failure_preserves_successful_push_and_allows_retry() {
    let fixture = Fixture::new();
    fixture.set_config_raw(
        "[delivery]\npush_session_branches = true\n[broker.pr]\nwatch_on_start = true\n",
    );
    let (session, _) = fixture.session_with_commit();
    let failure = fixture.storage.owner_path().join("pr-state.fail-watch");
    std::fs::write(&failure, "").unwrap();
    let first = json(&fixture.push(session, &["--pr"]));
    assert!(
        first["pr_watch_note"]
            .as_str()
            .unwrap()
            .contains("synthetic observation failure")
    );
    assert_eq!(
        fixture.remote_branch(first["branch"].as_str().unwrap()),
        Some(first["pushed_oid"].as_str().unwrap().to_string())
    );
    assert!(
        fixture
            .broker()
            .pull_request_watches(true)
            .unwrap()
            .is_empty()
    );
    std::fs::remove_file(failure).unwrap();
    let second = json(&fixture.push(session, &["--pr"]));
    assert!(second["pr_watch_id"].is_i64());
    assert!(second.get("pr_watch_note").is_none());
}

#[test]
fn automatic_pr_watch_observation_has_a_finite_deadline() {
    let fixture = Fixture::new();
    fixture.set_config_raw(
        "[delivery]\npush_session_branches = true\n[broker.pr]\nwatch_on_start = true\n",
    );
    let (session, _) = fixture.session_with_commit();
    std::fs::write(fixture.storage.owner_path().join("pr-state.slow-watch"), "").unwrap();
    let report = json(&fixture.push(session, &["--pr"]));
    assert!(
        report["pr_watch_note"]
            .as_str()
            .unwrap()
            .contains("three-second deadline")
    );
    assert!(
        fixture
            .broker()
            .pull_request_watches(true)
            .unwrap()
            .is_empty()
    );
}

/// The busiest repository spent ~2.9 s of every push fetching the default
/// branch it had fetched moments before. A push within a minute of a
/// successful fetch compares against the tracking ref that fetch left.
#[test]
fn a_push_reuses_a_default_branch_fetch_from_moments_before() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, _) = fixture.session_with_commit();
    json(&fixture.push(session, &[]));
    let recorded: i64 = fixture
        .default_branch_fetch_record()
        .expect("the push's fetch is recorded")
        .parse()
        .expect("a successful fetch records its time");
    assert!(recorded <= now_ms());
    let cached = fixture.tracking_main();
    fixture.land_on_remote_only("moved");

    // With its own remote read the push would see the move and fetch; the
    // reuse is what remains when that read is unavailable or turned off.
    let id = session.to_string();
    let report = json(&fixture.run_with_env(
        &["push", "--session", &id, "--json"],
        &[("AETHYME_PUSH_FETCH_SKIP_UNMOVED", "off")],
    ));

    assert_eq!(fixture.tracking_main(), cached, "no fetch ran: {report}");
    assert!(
        report.get("default_branch_fetch_skipped_unmoved").is_none(),
        "{report}"
    );
    let age = report["default_branch_fetch_age_seconds"]
        .as_u64()
        .unwrap_or_else(|| panic!("the report says the fetch was reused: {report}"));
    assert!(age <= 60, "{report}");
    assert_eq!(report["default_branch"]["behind"], 0, "{report}");
}

#[test]
fn a_push_fetches_when_the_recorded_fetch_is_old_unreadable_or_in_the_future() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, _) = fixture.session_with_commit();
    json(&fixture.push(session, &[]));

    for (name, record) in [
        ("old", Some((now_ms() - 120_000).to_string())),
        ("future", Some((now_ms() + 120_000).to_string())),
        ("unreadable", None),
    ] {
        match record {
            Some(record) => fixture.record_default_branch_fetch(&record),
            None => fixture.record_default_branch_fetch("not a time"),
        }
        let landed = fixture.land_on_remote_only(name);

        let report = json(&fixture.push(session, &[]));

        assert_eq!(fixture.tracking_main(), landed, "{name}: push fetched");
        assert!(
            report.get("default_branch_fetch_age_seconds").is_none(),
            "{name}: {report}"
        );
        assert!(
            report["default_branch"]["behind"].as_u64() > Some(0),
            "{name}: {report}"
        );
    }
}

#[test]
fn a_push_fetches_when_the_last_default_branch_fetch_failed() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, _) = fixture.session_with_commit();
    json(&fixture.push(session, &[]));
    // Sync's fetch fails while the remote has no default branch, and says so
    // in the record.
    let remote_main = git_output(&fixture.remote, &["rev-parse", "refs/heads/main"]);
    git(&fixture.remote, &["update-ref", "-d", "refs/heads/main"]);
    fixture.run(&["sync", "--session", &session.to_string(), "--json"]);
    git(
        &fixture.remote,
        &["update-ref", "refs/heads/main", &remote_main],
    );
    // A failed fetch may be journaled with an unknown outcome; settle it as
    // an operator would, so the push below is not write-blocked by it.
    let mut broker = fixture.broker();
    let unknown: Vec<i64> = broker
        .store()
        .pending_coordinated_operations()
        .unwrap()
        .into_iter()
        .filter(|operation| operation.status == aethyme_broker::OperationStatus::OutcomeUnknown)
        .map(|operation| operation.id)
        .collect();
    for id in unknown {
        broker
            .reconcile_coordinated_operation(id, false, "the remote had no default branch")
            .unwrap();
    }
    drop(broker);
    assert_eq!(
        fixture.default_branch_fetch_record().as_deref(),
        Some("failed")
    );
    let landed = fixture.land_on_remote_only("after-failure");

    let report = json(&fixture.push(session, &[]));

    assert_eq!(fixture.tracking_main(), landed, "push fetched: {report}");
    assert!(
        report.get("default_branch_fetch_age_seconds").is_none(),
        "{report}"
    );
}

/// `--pr` measures the change against the default branch, so it must not
/// measure against a copy another command fetched.
#[test]
fn a_push_that_opens_a_pull_request_always_fetches() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, _) = fixture.session_with_commit();
    json(&fixture.push(session, &[]));
    let landed = fixture.land_on_remote_only("before-pr");

    let report = json(&fixture.push(session, &["--pr"]));

    assert_eq!(report["pr"]["number"], 7, "{report}");
    assert_eq!(
        fixture.tracking_main(),
        landed,
        "push --pr fetched: {report}"
    );
    assert!(
        report.get("default_branch_fetch_age_seconds").is_none(),
        "{report}"
    );
}

#[test]
fn reuse_of_a_recent_default_branch_fetch_can_be_turned_off() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, _) = fixture.session_with_commit();
    json(&fixture.push(session, &[]));
    let landed = fixture.land_on_remote_only("reuse-off");

    let id = session.to_string();
    let report = json(&fixture.run_with_env(
        &["push", "--session", &id, "--json"],
        &[("AETHYME_PUSH_FETCH_REUSE", "off")],
    ));

    assert_eq!(fixture.tracking_main(), landed, "push fetched: {report}");
    assert!(
        report.get("default_branch_fetch_age_seconds").is_none(),
        "{report}"
    );
}

/// Only `push` reuses a recent fetch: `sync` exists to catch up with the
/// default branch as it is now.
#[test]
fn sync_fetches_even_right_after_a_push_fetched() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, _) = fixture.session_with_commit();
    json(&fixture.push(session, &[]));
    let landed = fixture.land_on_remote_only("before-sync");

    fixture.run(&["sync", "--session", &session.to_string(), "--json"]);

    assert_eq!(fixture.tracking_main(), landed, "sync fetched");
}

/// Pushes come minutes apart, so the 60-second reuse almost never fired and
/// almost every push fetched a default branch that had not moved. The push
/// already reads the remote under the lock; that read now carries the
/// default branch too, and a remote default branch exactly where the
/// tracking ref is leaves nothing to fetch.
#[test]
fn a_push_skips_the_default_branch_fetch_when_the_remote_default_has_not_moved() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    json(&fixture.push(session, &[]));
    fixture.commit(&worktree, "feature.txt", "two\n", "feat: second step");
    // An old record: the reuse alone would fetch.
    fixture.record_default_branch_fetch(&(now_ms() - 600_000).to_string());
    let fetches = fixture.default_branch_fetches();
    let before = now_ms();

    let report = json(&fixture.push(session, &[]));

    assert_eq!(
        report["default_branch_fetch_skipped_unmoved"], true,
        "{report}"
    );
    assert_eq!(
        fixture.default_branch_fetches(),
        fetches,
        "no default-branch fetch was journaled: {report}"
    );
    let age = report["default_branch_fetch_age_seconds"]
        .as_u64()
        .unwrap_or_else(|| panic!("the age counts from the push's remote read: {report}"));
    assert!(age <= 60, "{report}");
    assert_eq!(report["default_branch"]["behind"], 0, "{report}");
    assert!(report.get("default_branch_note").is_none(), "{report}");
    // The proof stands for a fetch started when the read started.
    let recorded: i64 = fixture
        .default_branch_fetch_record()
        .expect("the proof is recorded")
        .parse()
        .expect("as a time");
    assert!(
        (before..=now_ms()).contains(&recorded),
        "recorded the read's start: {recorded}"
    );
}

/// A remote read that shows the default branch moved means only a fetch can
/// bring the comparison up to date, even when a fetch is recent enough to
/// reuse.
#[test]
fn a_push_fetches_when_its_remote_read_shows_the_default_branch_moved() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, _) = fixture.session_with_commit();
    json(&fixture.push(session, &[]));
    fixture.record_default_branch_fetch(&now_ms().to_string());
    let landed = fixture.land_on_remote_only("moved-under-read");
    let fetches = fixture.default_branch_fetches();

    let report = json(&fixture.push(session, &[]));

    assert_eq!(fixture.tracking_main(), landed, "push fetched: {report}");
    assert_eq!(fixture.default_branch_fetches(), fetches + 1, "{report}");
    assert!(
        report.get("default_branch_fetch_skipped_unmoved").is_none(),
        "{report}"
    );
    assert!(
        report.get("default_branch_fetch_age_seconds").is_none(),
        "{report}"
    );
    assert_eq!(report["default_branch"]["behind"], 1, "{report}");
}

/// The push reads its push URL; the fetch reads the fetch URL. When they are
/// not the same, what the push read proves nothing about the fetch.
#[test]
fn a_push_fetches_when_the_push_url_differs_from_the_fetch_url() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    git(
        &fixture.repo,
        &[
            "config",
            "remote.origin.pushurl",
            "ssh://git@github.com/acme/project.git",
        ],
    );
    let (session, _) = fixture.session_with_commit();
    let fetches = fixture.default_branch_fetches();

    let report = json(&fixture.push(session, &[]));

    assert_eq!(fixture.default_branch_fetches(), fetches + 1, "{report}");
    assert!(
        report.get("default_branch_fetch_skipped_unmoved").is_none(),
        "{report}"
    );
    assert!(
        report.get("default_branch_fetch_age_seconds").is_none(),
        "{report}"
    );
}

#[test]
fn skipping_an_unmoved_default_branch_fetch_can_be_turned_off() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, _) = fixture.session_with_commit();
    let fetches = fixture.default_branch_fetches();

    let id = session.to_string();
    let report = json(&fixture.run_with_env(
        &["push", "--session", &id, "--json"],
        &[("AETHYME_PUSH_FETCH_SKIP_UNMOVED", "off")],
    ));

    assert_eq!(fixture.default_branch_fetches(), fetches + 1, "{report}");
    assert!(
        report.get("default_branch_fetch_skipped_unmoved").is_none(),
        "{report}"
    );
}

/// `--pr` keeps fetching after it opens the pull request, even when nothing
/// moved: its size measurement should see the default branch as it is then.
#[test]
fn a_push_that_opens_a_pull_request_fetches_even_when_nothing_moved() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, _) = fixture.session_with_commit();
    let fetches = fixture.default_branch_fetches();

    let report = json(&fixture.push(session, &["--pr"]));

    assert_eq!(report["pr"]["number"], 7, "{report}");
    assert_eq!(fixture.default_branch_fetches(), fetches + 1, "{report}");
    assert!(
        report.get("default_branch_fetch_skipped_unmoved").is_none(),
        "{report}"
    );
}

/// Unknown-outcome recovery compares the remote with the pre-push value the
/// plan journaled. Reading the default branch in the same `ls-remote` must
/// leave that plan exactly as it was: one destination, the session branch,
/// with the remote's value before this push.
#[test]
fn reading_the_default_branch_leaves_the_recovery_plan_unchanged() {
    let fixture = Fixture::new();
    fixture.authorize(true);
    let (session, worktree) = fixture.session_with_commit();
    let first = json(&fixture.push(session, &[]));
    let branch = first["branch"].as_str().unwrap().to_string();
    let first_oid = first["pushed_oid"].as_str().unwrap().to_string();
    let plan = fixture.last_push_plan();
    assert_eq!(plan["planning"], "planned", "{plan}");
    assert_eq!(
        plan["plan"]["destinations"],
        serde_json::json!([{
            "destination_ref": format!("refs/heads/{branch}"),
            "pre_push_sha": null,
            "proposed_sha": first_oid,
        }]),
        "{plan}"
    );

    fixture.commit(&worktree, "feature.txt", "two\n", "feat: second step");
    let second = json(&fixture.push(session, &[]));
    assert_eq!(
        second["default_branch_fetch_skipped_unmoved"], true,
        "{second}"
    );
    let plan = fixture.last_push_plan();
    assert_eq!(plan["planning"], "planned", "{plan}");
    assert_eq!(
        plan["plan"]["destinations"],
        serde_json::json!([{
            "destination_ref": format!("refs/heads/{branch}"),
            "pre_push_sha": first_oid,
            "proposed_sha": second["pushed_oid"],
        }]),
        "the default branch never enters the recovery plan: {plan}"
    );
    assert!(
        !plan.to_string().contains("refs/heads/main"),
        "the default branch never enters the recovery plan: {plan}"
    );
}

// Set AETHYME_TEST_REAL_JJ to an absolute executable path to exercise the
// optional backend without enabling JJ in the surrounding pure-Git fixtures.
fn real_jj_fixture() -> Option<Fixture> {
    let jj = std::env::var_os("AETHYME_TEST_REAL_JJ")?;
    let fixture = Fixture::new();
    std::os::unix::fs::symlink(std::fs::canonicalize(jj).unwrap(), fixture.bin.join("jj")).unwrap();
    git(&fixture.repo, &["config", "user.name", "Fixture"]);
    git(
        &fixture.repo,
        &["config", "user.email", "fixture@example.invalid"],
    );
    fixture.set_config_raw("[vcs]\nbackend = 'jj'\n[delivery]\npush_session_branches = true\n");
    fixture.git_env(&["remote", "set-head", "origin", "main"]);
    Some(fixture)
}

fn run_real_jj_broker(fixture: &Fixture, args: &[&str]) -> Output {
    let config = fixture.storage.owner_path().join("jj-config");
    fixture.run_with_env(
        args,
        &[
            ("XDG_CONFIG_HOME", config.to_str().unwrap()),
            ("JJ_USER", "Fixture"),
            ("JJ_EMAIL", "fixture@example.invalid"),
        ],
    )
}

fn successful_jj_broker(fixture: &Fixture, args: &[&str]) -> serde_json::Value {
    let output = run_real_jj_broker(fixture, args);
    assert!(
        output.status.success(),
        "{args:?}: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn colocated_sync_merges_published_history_and_preserves_pending_changes() {
    let Some(fixture) = real_jj_fixture() else {
        return;
    };
    let run = |args: &[&str]| successful_jj_broker(&fixture, args);
    let started = run(&["start", "--task", "published sync", "--json"]);
    let checkout = Path::new(started["worktree_path"].as_str().unwrap());
    let session = started["id"].as_i64().unwrap().to_string();
    let branch = started["branch"].as_str().unwrap();
    fixture.commit(checkout, "session.txt", "session\n", "session change");
    let published = git_output(checkout, &["rev-parse", "HEAD"]);
    run(&["push", "--session", &session, "--json"]);
    fixture.commit(&fixture.repo, "baseline.txt", "new base\n", "advance main");
    git(
        &fixture.repo,
        &["push", "-q", fixture.remote.to_str().unwrap(), "main"],
    );
    let upstream = git_output(&fixture.remote, &["rev-parse", "refs/heads/main"]);
    let pending = checkout.join("session.txt");
    std::fs::write(&pending, "unsaved\n").unwrap();
    let sync = ["sync", "--session", &session, "--json"];
    let refused = run_real_jj_broker(&fixture, &sync);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stdout).contains("clean working copy"));
    assert_eq!(std::fs::read_to_string(&pending).unwrap(), "unsaved\n");
    assert_eq!(git_output(checkout, &["rev-parse", "HEAD"]), published);

    std::fs::write(&pending, "session\n").unwrap();
    let synced = run(&sync);
    assert_eq!(synced["outcome"], "synced", "{synced}");
    assert_eq!(synced["strategy"], "merge", "{synced}");
    assert_eq!(git_output(checkout, &["rev-parse", "HEAD^1"]), published);
    assert_eq!(git_output(checkout, &["rev-parse", "HEAD^2"]), upstream);
    assert_eq!(
        git_output(
            &fixture.remote,
            &["rev-parse", &format!("refs/heads/{branch}")]
        ),
        published,
    );
    assert_eq!(run(&sync)["outcome"], "already_current");
    let ledger =
        std::fs::read_to_string(fixture.repo.join(".aethyme/telemetry/events.jsonl")).unwrap();
    let merge_event = ledger
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|event| {
            event["stage"] == "rebase_sync"
                && event["outcome"] == "ok"
                && event["metadata_json"]["strategy"] == "merge"
        })
        .unwrap();
    assert_eq!(merge_event["metadata_json"]["rebased"], false);
    assert_eq!(merge_event["metadata_json"]["rebase_count"], 0);
}

#[test]
fn colocated_workspace_lifecycle_preserves_canonical_git_files() {
    let Some(fixture) = real_jj_fixture() else {
        return;
    };
    let tracked = fixture.repo.join("tracked.txt");
    std::fs::write(&tracked, "staged change\n").unwrap();
    git(&fixture.repo, &["add", "tracked.txt"]);
    std::fs::write(&tracked, "staged and unstaged changes\n").unwrap();
    let local_note = fixture.repo.join("local-note.txt");
    std::fs::write(&local_note, "untracked canonical file\n").unwrap();
    let status = || git_output(&fixture.repo, &["status", "--porcelain=v1"]);
    let staged = || git_output(&fixture.repo, &["diff", "--cached", "--binary"]);
    let unstaged = || git_output(&fixture.repo, &["diff", "--binary"]);
    let baseline_status = status();
    let baseline_staged = staged();
    let baseline_unstaged = unstaged();
    assert_eq!(baseline_status, "MM tracked.txt\n?? local-note.txt");

    let verify_checkout = || {
        assert_eq!(status(), baseline_status);
        assert_eq!(staged(), baseline_staged);
        assert_eq!(unstaged(), baseline_unstaged);
        assert_eq!(
            std::fs::read_to_string(&local_note).unwrap(),
            "untracked canonical file\n"
        );
    };
    let started = successful_jj_broker(
        &fixture,
        &["start", "--task", "exercise canonical checkout", "--json"],
    );
    let worktree = Path::new(started["worktree_path"].as_str().unwrap());
    assert_eq!(
        std::fs::read_to_string(worktree.join("tracked.txt")).unwrap(),
        "base\n"
    );
    assert!(!worktree.join("local-note.txt").exists());
    verify_checkout();

    // Provisioning snapshots the canonical JJ workspace (the forget no longer
    // does). A file created after init must stay untracked during cleanup as
    // well.
    let later_note = fixture.repo.join("later-note.txt");
    std::fs::write(&later_note, "created after JJ init\n").unwrap();
    let session_id = started["id"].as_i64().unwrap().to_string();
    successful_jj_broker(&fixture, &["finish", "--session", &session_id, "--json"]);
    assert!(!worktree.exists());
    assert!(status().lines().any(|line| line == "?? later-note.txt"));
    std::fs::remove_file(later_note).unwrap();
    verify_checkout();
}

#[test]
fn colocated_train_runs_git_pre_push_before_native_bookmark_transfer() {
    let Some(fixture) = real_jj_fixture() else {
        return;
    };
    let run = |args: &[&str]| run_real_jj_broker(&fixture, args);
    let successful = |args: &[&str]| successful_jj_broker(&fixture, args);
    let mut sessions = Vec::new();
    for file in ["first.txt", "second.txt"] {
        let started = successful(&["start", "--task", file, "--json"]);
        let worktree = Path::new(started["worktree_path"].as_str().unwrap());
        fixture.commit(worktree, file, "session change\n", &format!("add {file}"));
        sessions.push(started["id"].as_i64().unwrap());
    }
    fixture.commit(
        &fixture.repo,
        "baseline.txt",
        "new base\n",
        "default branch advanced",
    );
    // Advance the server without using the configured remote alias so this
    // push cannot refresh the local tracking ref that sync is meant to fetch.
    git(
        &fixture.repo,
        &["push", "-q", fixture.remote.to_str().unwrap(), "main"],
    );
    let pushed_base = git_output(&fixture.remote, &["rev-parse", "refs/heads/main"]);
    assert_ne!(fixture.tracking_main(), pushed_base);
    for id in &sessions {
        let sync = successful(&["sync", "--session", &id.to_string(), "--json"]);
        assert_eq!(sync["default_commit"], pushed_base, "{sync}");
        assert_eq!(sync["fetched"], true, "{sync}");
        let report = successful(&["submit", "--session", &id.to_string(), "--json"]);
        assert_eq!(report["entry"]["status"], "verified");
    }

    let hooks = fixture.storage.owner_path().join("train-hooks");
    std::fs::create_dir(&hooks).unwrap();
    git(
        &fixture.repo,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    );
    let hook = hooks.join("pre-push");
    write_executable(
        &hook,
        "#!/bin/sh\necho 'fixture pre-push refused' >&2\nexit 41\n",
    );
    let rejected = run(&["train", "--json"]);
    assert!(!rejected.status.success());
    assert!(
        String::from_utf8_lossy(&rejected.stdout).contains("fixture pre-push refused")
            || String::from_utf8_lossy(&rejected.stderr).contains("fixture pre-push refused")
    );
    assert!(git_output(&fixture.remote, &["for-each-ref", "refs/heads/agent/"]).is_empty());

    fixture.commit(
        &fixture.repo,
        "advanced.txt",
        "arrived during the pre-push check\n",
        "advance the default branch again",
    );
    let next_base = git_output(&fixture.repo, &["rev-parse", "HEAD"]);
    write_executable(
        &hook,
        &format!("#!/bin/sh\ngit push --no-verify origin {next_base}:refs/heads/main\n"),
    );
    let stale = run(&["push", "--train", "--json"]);
    assert!(!stale.status.success());
    let stale_report: serde_json::Value = serde_json::from_slice(&stale.stdout).unwrap();
    assert!(
        stale_report["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("retry broker train")),
        "{stale_report}"
    );
    assert!(git_output(&fixture.remote, &["for-each-ref", "refs/heads/agent/"]).is_empty());

    write_executable(&hook, "#!/bin/sh\nexit 0\n");
    std::fs::write(
        fixture.repo.join("local-note.txt"),
        "untracked after init\n",
    )
    .unwrap();
    let train = successful(&["train", "--json"]);
    assert_eq!(
        git_output(&fixture.repo, &["status", "--porcelain=v1"]),
        "?? local-note.txt"
    );
    assert_eq!(train["base_target_sha"], next_base);
    let branch = train["branch"].as_str().unwrap();
    let head = train["head_commit_sha"].as_str().unwrap();
    assert_eq!(train["session_ids"], serde_json::json!(sessions));
    assert_eq!(train["pr_number"], 7);
    assert_eq!(
        git_output(
            &fixture.remote,
            &["rev-parse", &format!("refs/heads/{branch}")]
        ),
        head
    );
    let operations = fixture.broker().store().coordinated_operations().unwrap();
    assert!(operations.iter().any(|operation| {
        operation.scope.ends_with(":push")
            && operation.details_json.as_deref().is_some_and(|details| {
                serde_json::from_str::<serde_json::Value>(details).unwrap()["transport"] == "jj"
            })
    }));
    assert!(
        operations.iter().any(|operation| {
            operation.command_json.contains("\"fetch\"")
                && operation.command_json.contains("refs/remotes/origin/main")
                && operation.status.as_str() == "succeeded"
        }),
        "expected the exact default-branch fetch in the operation journal: {operations:#?}"
    );
}

#[test]
fn colocated_train_and_sync_write_runtime_audit_events() {
    let Some(fixture) = real_jj_fixture() else {
        return;
    };
    let started_at = std::time::Instant::now();
    let run = |args: &[&str]| successful_jj_broker(&fixture, args);
    let start = |name| {
        let report = run(&["start", "--task", name, "--json"]);
        (
            report["id"].as_i64().unwrap(),
            PathBuf::from(report["worktree_path"].as_str().unwrap()),
        )
    };
    let (conflicted_id, conflicted_path) = start("sync audit");
    fixture.commit(
        &conflicted_path,
        "tracked.txt",
        "agent\n",
        "change tracked file",
    );
    fixture.commit(
        &fixture.repo,
        "tracked.txt",
        "upstream\n",
        "advance tracked file",
    );
    git(
        &fixture.repo,
        &["push", "-q", fixture.remote.to_str().unwrap(), "main"],
    );
    let base = git_output(&fixture.remote, &["rev-parse", "refs/heads/main"]);
    let conflict = run(&["sync", "--all", "--json"]);
    assert_eq!(conflict["failures"], serde_json::json!([]));
    assert_eq!(
        conflict["reports"][0]["conflicts"],
        serde_json::json!(["tracked.txt"])
    );
    let notice = conflicted_path.join(".aethyme/broker-action-required.md");
    assert!(notice.is_file());
    std::fs::write(conflicted_path.join("tracked.txt"), "resolved\n").unwrap();
    let resolved = run(&["sync", "--all", "--json"]);
    assert_eq!(resolved["reports"][0]["conflicts"], serde_json::json!([]));
    assert!(!notice.exists());

    let (first_id, first_path) = start("train audit first");
    let (second_id, second_path) = start("train audit second");
    let train_file = "train conflict.txt";
    for (id, path, text) in [
        (first_id, first_path, "first\n"),
        (second_id, second_path, "second\n"),
    ] {
        fixture.commit(&path, train_file, text, "add shared path");
        let submitted = run(&["submit", "--session", &id.to_string(), "--json"]);
        assert_eq!(submitted["entry"]["status"], "verified");
    }
    let train = run(&["train", "--json"]);
    assert_eq!(train["session_ids"], serde_json::json!([first_id]));
    let train_id = train["train_id"].as_str().unwrap();

    let mirror =
        std::fs::read_to_string(fixture.repo.join(".aethyme/telemetry/events.jsonl")).unwrap();
    let events = mirror
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    let session_event = |id, stage| {
        events
            .iter()
            .find(|event| event["session_id"] == id && event["stage"] == stage)
            .unwrap_or_else(|| panic!("missing runtime {stage} event for session {id}"))
    };
    let database = rusqlite::Connection::open(fixture.repo.join(".aethyme/broker.db")).unwrap();
    for (id, stage, outcome, expected_base, paths) in [
        (conflicted_id, "workspace_create", "ok", None, &[][..]),
        (
            conflicted_id,
            "rebase_sync",
            "conflict",
            Some(base.as_str()),
            &["tracked.txt"][..],
        ),
        (
            conflicted_id,
            "conflict_detected",
            "conflict",
            Some(base.as_str()),
            &["tracked.txt"][..],
        ),
        (
            conflicted_id,
            "conflict_resolved",
            "ok",
            Some(base.as_str()),
            &["tracked.txt"][..],
        ),
        (
            second_id,
            "train_bisect",
            "bisected",
            Some(base.as_str()),
            &[train_file][..],
        ),
        (
            first_id,
            "train_assemble",
            "ok",
            Some(base.as_str()),
            &[][..],
        ),
        (first_id, "pr_push", "ok", Some(base.as_str()), &[][..]),
    ] {
        let event = session_event(id, stage);
        assert_eq!(event["outcome"], outcome, "{event}");
        let creation = session_event(id, "workspace_create");
        assert!(
            creation["jj_change_id"]
                .as_str()
                .is_some_and(|id| !id.is_empty()),
            "missing colocated workspace identity: {creation}"
        );
        assert!(!creation["trace_id"].as_str().unwrap().is_empty());
        assert_eq!(event["trace_id"], creation["trace_id"]);
        assert_eq!(event["conflicted_files_json"], serde_json::json!(paths));
        if let Some(expected_base) = expected_base {
            assert_eq!(event["base_target_sha"], expected_base);
        }
        let duration = event["duration_ms"].as_u64().unwrap();
        assert!(u128::from(duration) <= started_at.elapsed().as_millis());
        if stage == "conflict_resolved" {
            assert!(duration > 0);
        }
        if stage.starts_with("train_") || stage == "pr_push" {
            assert_eq!(event["train_id"], train_id);
        }
        let row: (String, String, i64, String) = database
            .query_row(
                "SELECT trace_id, stage, duration_ms, conflicted_files_json
                 FROM broker_events WHERE event_id = ?1",
                [event["event_id"].as_i64().unwrap()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(event["trace_id"], row.0);
        assert_eq!(event["stage"], row.1);
        assert_eq!(event["duration_ms"], row.2);
        assert_eq!(
            event["conflicted_files_json"],
            serde_json::from_str::<serde_json::Value>(&row.3).unwrap()
        );
    }
}
