//! A repository with three public records, delivery rules, a failing gate and
//! one real session, driven only through the built router.
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// The conversation that runs `broker start`.
pub const STARTER: &str = "conversation-one";
/// What every delivery of a record begins with.
pub const HEADER: &str = "Repository knowledge (";

pub struct Fixture {
    host: tempfile::TempDir,
    pub repo: PathBuf,
    pub worktree: PathBuf,
    pub session: String,
    /// `broker start --json`.
    pub started: Value,
}

pub fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(root)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

impl Fixture {
    pub fn new(enabled: bool) -> Self {
        let host = tempfile::tempdir().unwrap();
        let root = host.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("worktrees")).unwrap();
        let repo = root.join("repo");
        for (path, text) in [
            (".gitignore", "/.aethyme/\n"),
            (
                "docs/quota.md",
                "The mirror refuses uploads above the quota.\n",
            ),
            (
                "docs/leases.md",
                "A lease conflict informs the peer and blocks nothing.\n",
            ),
            (
                "docs/room.md",
                "The reading room shows each record to people.\n",
            ),
            ("src/mirror/quota.rs", "\n"),
            ("src/lease.rs", "\n"),
            ("src/room.rs", "\n"),
            ("src/other.rs", "\n"),
            (
                ".aethyme/gates.toml",
                "[[gate]]\nname = \"unit\"\ncommand = \"exit 7\"\n",
            ),
        ] {
            let path = repo.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-qm", "source"]);
        let mut fixture = Self {
            host,
            worktree: repo.clone(),
            repo,
            session: String::new(),
            started: Value::Null,
        };
        let document = |slug: &str, title: &str| {
            json!({"slug":slug,"title":title,"language":"en",
                "path":format!("docs/{slug}.md"),"first":1,"last":1})
        };
        let mut selection = json!({"domain":"product","documents":[
            document("quota", "Mirror quota"),
            document("leases", "Path leases"),
            document("room", "Reading room")]});
        let mut token = "preview".to_owned();
        for _ in 0..2 {
            let grant = [("AETHYME_KNOWLEDGE_K6", "1"), ("AETHYME_KNOWLEDGE_K2", "1")];
            let args = ["knowledge", "curate", "--allow-write", "initial", &token];
            let output = fixture.run(&fixture.repo, &args, &grant, &selection.to_string());
            assert!(output.status.success(), "{output:?}");
            let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
            if token == "preview" {
                token = reply["result"]["candidate_revision"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                selection = reply["result"]["selection"].clone();
            }
        }
        let id = |slug: &str| {
            let documents = selection["documents"].as_array().unwrap();
            let found = documents.iter().find(|d| d["slug"] == slug).unwrap();
            found["id"].as_str().unwrap().to_owned()
        };
        let rules = json!({"schema_version":1,"people_only":["docs/room.md"],"governs":{
            id("quota"):{"paths":["src/mirror/"]},
            id("leases"):{"paths":["src/lease.rs"],"gates":["unit"]},
            id("room"):{"paths":["src/room.rs"],"gates":["unit"]}}});
        let aethyme = fixture.repo.join(".aethyme");
        std::fs::write(aethyme.join("knowledge/delivery.json"), rules.to_string()).unwrap();
        let shared = [".aethyme/knowledge", ".aethyme/gates.toml"];
        git(&fixture.repo, &["add", "-f", shared[0], shared[1]]);
        git(&fixture.repo, &["commit", "-qm", "catalogue"]);
        let setting = format!("[knowledge]\nenabled = {enabled}\n");
        std::fs::write(aethyme.join("config.toml"), setting).unwrap();
        let task = "change the mirror quota and the reading room";
        let args = ["broker", "start", "--task", task, "--short-name", "quota"];
        let output = fixture.run(
            &fixture.repo,
            &[&args[..], &["--json"]].concat(),
            &[("CLAUDE_CODE_SESSION_ID", STARTER)],
            "",
        );
        assert!(output.status.success(), "{output:?}");
        let started: Value = serde_json::from_slice(&output.stdout).unwrap();
        let field = |name: &str| {
            let nested = &started["session"][name];
            let own = &started[name];
            (if own.is_null() { nested } else { own }).clone()
        };
        fixture.session = field("id").as_i64().unwrap().to_string();
        fixture.worktree = field("worktree_path").as_str().unwrap().into();
        fixture.started = started;
        fixture
    }

    /// The router with `input` on stdin and private host state. No knowledge
    /// variable and no conversation is inherited.
    pub fn run(&self, cwd: &Path, args: &[&str], envs: &[(&str, &str)], input: &str) -> Output {
        let host = self.host.path().canonicalize().unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_aethyme"));
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy().into_owned();
            if name.starts_with("AETHYME_KNOWLEDGE_")
                || [
                    "AETHYME_REPO",
                    "AETHYME_AGENT",
                    "AETHYME_BROKER_DB",
                    "AETHYME_SESSION_TAB_NAME",
                    "AETHYME_CHAU7_TAB_NAME",
                    "CLAUDE_CODE_SESSION_ID",
                    "CODEX_THREAD_ID",
                ]
                .contains(&name.as_str())
            {
                command.env_remove(&name);
            }
        }
        let mut child = command
            .current_dir(cwd)
            .args(args)
            .env("AETHYME_WORKTREE_ROOT", host.join("worktrees"))
            .env("AETHYME_HOST_CACHE_DIR", host.join("cache"))
            .env("AETHYME_HOST_STATE_DIR", host.join("host-state"))
            .env("AETHYME_AGENT_PID", std::process::id().to_string())
            .env("AETHYME_UPDATE_CHECK", "off")
            .env("AETHYME_CHAU7_MCP_BRIDGE", "/__no_chau7_bridge__")
            .envs(envs.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        // A command that reads no input may have closed it already.
        let _ = stdin.write_all(input.as_bytes());
        drop(stdin);
        child.wait_with_output().unwrap()
    }

    /// One hook event sent from `cwd`, as the plugin does.
    pub fn hook(&self, cwd: &Path, name: &str, event: &Value) -> String {
        let args = ["hook", name, "--repo", cwd.to_str().unwrap()];
        let output = self.run(cwd, &args, &[], &event.to_string());
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }
}
