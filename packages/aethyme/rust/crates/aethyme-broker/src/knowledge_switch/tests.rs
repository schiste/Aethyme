use super::*;

#[test]
fn absent_is_off_and_only_a_true_boolean_is_on() {
    for off in [
        "",
        "schema = 1\n",
        "[knowledge]\n",
        "[knowledge]\nenabled = false\n",
    ] {
        assert!(!enabled_in(off), "{off:?}");
    }
    assert!(enabled_in("[knowledge]\nenabled = true\n"));
}

#[test]
fn a_malformed_value_is_off() {
    for bad in [
        "[knowledge]\nenabled = \"true\"\n",
        "[knowledge]\nenabled = 1\n",
        "knowledge = true\n",
        "[knowledge\nenabled = true\n",
    ] {
        assert!(!enabled_in(bad), "{bad:?}");
    }
}

/// A repository whose default branch holds `committed` and whose checkout has
/// since been edited to `edited`.
fn setting_for(committed: &str, edited: &str) -> bool {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(root)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}");
    };
    std::fs::create_dir(root.join(".aethyme")).unwrap();
    std::fs::write(root.join(".aethyme/config.toml"), committed).unwrap();
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "fixture"]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    std::fs::write(root.join(".aethyme/config.toml"), edited).unwrap();
    enabled_for(root)
}

#[test]
fn the_committed_default_branch_decides_over_an_unreviewed_checkout() {
    let on = "[knowledge]\nenabled = true\n";
    let off = "schema = 1\n";
    assert!(!setting_for(off, on));
    assert!(setting_for(on, off));
}
