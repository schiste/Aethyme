//! The prompt hook reads which checkout it is in from the checkout's own
//! files, and a session start does for its own and the main checkout. Hooks
//! ask Git once per other checkout. Every other command, and the
//! prompt hook with in-process Git reads turned off, still asks Git: `finish`
//! and cleanup act on the answer, and their handling of a Git that hangs or
//! fails depends on asking.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};

const GIT: &str = "/usr/bin/git";

#[test]
fn hooks_ask_git_which_checkout_this_is_at_most_once() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let repo = base.join("repo");
    std::fs::create_dir_all(repo.join(".aethyme")).unwrap();
    std::fs::create_dir(base.join("worktrees")).unwrap();
    std::fs::write(repo.join(".gitignore"), "/.aethyme/\n").unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "-A"],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "i",
        ],
    ] {
        let status = Command::new(GIT).args(args).current_dir(&repo).status();
        assert!(status.unwrap().success(), "{args:?}");
    }
    let bin = base.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let shim = bin.join("git");
    let script = "#!/bin/sh\nprintf '%s %s\\n' \"$PWD\" \"$*\" >>\"$TEST_GIT_LOG\"\nexec /usr/bin/git \"$@\"\n";
    std::fs::write(&shim, script).unwrap();
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();

    let identity_questions = |name: &str, args: &[&str], in_process: &str| {
        let log = base.join(name);
        let output = Command::new(env!("CARGO_BIN_EXE_aethyme"))
            .args(args)
            .current_dir(&repo)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("TEST_GIT_LOG", &log)
            .env("AETHYME_GIT_IN_PROCESS", in_process)
            .env("AETHYME_WORKTREE_ROOT", base.join("worktrees"))
            .env("AETHYME_HOST_CACHE_DIR", base.join("cache"))
            .env("AETHYME_HOST_STATE_DIR", base.join("host-state"))
            .env("AETHYME_UPDATE_CHECK", "off")
            .env_remove("AETHYME_BROKER_DB")
            .env_remove("AETHYME_REPO")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(output.status.success(), "{name}: {output:?}");
        let calls = std::fs::read_to_string(log).unwrap_or_default();
        let identity = |call: &&str| {
            call.ends_with("rev-parse --show-toplevel")
                || call.ends_with("rev-parse --git-common-dir")
        };
        let mut asked: Vec<_> = calls.lines().filter(identity).map(String::from).collect();
        asked.sort();
        asked
    };
    let asks_git = |name: &str, args: &[&str], in_process: &str| {
        let asked = identity_questions(name, args, in_process);
        asked.iter().any(|call| call.contains("--show-toplevel"))
    };
    let root = repo.to_str().unwrap();
    let hook = ["hook", "UserPromptSubmit", "--repo", root];
    let status = ["broker", "status", "--json"];
    assert!(asks_git("status", &status, "1"), "a broker command asks");
    assert!(!asks_git("hook", &hook, "1"), "the prompt hook does not");
    assert!(asks_git("hook-off", &hook, "0"), "the off switch applies");

    // A session start reads its own and the main checkout's identity from
    // files, and still asks about any other checkout it looks at.
    let start = ["hook", "SessionStart", "--repo", root];
    let asked = identity_questions("start", &start, "1");
    assert!(asked.is_empty(), "a session start asked {asked:?}");
    let asked = identity_questions("start-off", &start, "0");
    assert!(
        !asked.is_empty(),
        "the off switch applies to a session start"
    );
    let mut distinct = asked.clone();
    distinct.dedup();
    assert_eq!(asked, distinct, "the same question twice");
}
