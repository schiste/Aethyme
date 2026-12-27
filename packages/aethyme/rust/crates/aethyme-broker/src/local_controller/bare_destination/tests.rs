use super::*;

fn run_git(repo: &Path, args: &[&str]) -> Output {
    let mut command = git_command();
    command
        .env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_SYSTEM", null_config_path())
        .env("GIT_CONFIG_GLOBAL", null_config_path())
        .env("GIT_AUTHOR_NAME", "endpoint fixture")
        .env("GIT_AUTHOR_EMAIL", "endpoint@example.invalid")
        .env("GIT_COMMITTER_NAME", "endpoint fixture")
        .env("GIT_COMMITTER_EMAIL", "endpoint@example.invalid")
        .current_dir(repo)
        .args(args);
    let LimitedOutput::Completed(output) =
        output_limited(&mut command, Duration::from_secs(5), MAX_PROBE_STREAM_BYTES).unwrap()
    else {
        panic!("fixture Git command was not completed");
    };
    assert!(
        output.status.success(),
        "git {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn run_git_text(repo: &Path, args: &[&str]) -> String {
    String::from_utf8(run_git(repo, args).stdout)
        .unwrap()
        .trim()
        .to_string()
}

fn init_bare(path: &Path) {
    fs::create_dir(path).unwrap();
    run_git(path, &["init", "--bare", "-q"]);
}

fn init_update_instead_checkout(path: &Path) {
    fs::create_dir(path).unwrap();
    run_git(path, &["init", "-q"]);
    fs::write(path.join("tracked.txt"), "original checkout content\n").unwrap();
    run_git(path, &["add", "tracked.txt"]);
    run_git(path, &["commit", "-q", "-m", "baseline"]);
    run_git(
        path,
        &[
            "config",
            "--local",
            "receive.denyCurrentBranch",
            "updateInstead",
        ],
    );
}

fn init_bare_with_checked_out_linked_worktree(root: &Path, bare: &Path, linked: &Path) {
    init_bare(bare);
    let seed = root.join("seed");
    fs::create_dir(&seed).unwrap();
    run_git(&seed, &["init", "-q"]);
    run_git(&seed, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    fs::write(seed.join("tracked.txt"), "linked worktree baseline\n").unwrap();
    run_git(&seed, &["add", "tracked.txt"]);
    run_git(&seed, &["commit", "-q", "-m", "baseline"]);

    run_git(bare, &["remote", "add", "seed", seed.to_str().unwrap()]);
    run_git(bare, &["fetch", "-q", "seed", "main"]);
    run_git(bare, &["branch", "main", "FETCH_HEAD"]);
    run_git(bare, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    run_git(
        bare,
        &[
            "config",
            "--local",
            "receive.denyCurrentBranch",
            "updateInstead",
        ],
    );
    run_git(bare, &["worktree", "add", linked.to_str().unwrap(), "main"]);
}

fn err(raw: &str) -> String {
    validate_endpoint(raw).unwrap_err().to_string()
}

#[test]
fn accepts_only_the_exact_canonical_bare_git_directory() {
    let temp = tempfile::tempdir().unwrap();
    let bare = temp.path().join("publication.git");
    init_bare(&bare);
    let refs_before = run_git_text(&bare, &["for-each-ref", "--format=%(refname)"]);

    let accepted = validate_endpoint(bare.to_str().unwrap()).unwrap();
    assert_eq!(accepted.path(), bare.canonicalize().unwrap());
    accepted.revalidate().unwrap();
    assert_eq!(
        refs_before,
        run_git_text(&bare, &["for-each-ref", "--format=%(refname)"])
    );

    let nested = bare.join("objects");
    assert!(err(nested.to_str().unwrap()).contains("parent discovery"));
    assert!(err("relative-publication.git").contains("absolute local path"));
    assert!(err("file:///tmp/publication.git").contains("absolute local path"));
}

#[test]
fn rejects_update_instead_checkout_without_changing_its_ref_or_worktree() {
    let temp = tempfile::tempdir().unwrap();
    let checkout = temp.path().join("checkout");
    init_update_instead_checkout(&checkout);
    assert_eq!(
        run_git_text(&checkout, &["config", "--get", "receive.denyCurrentBranch"]),
        "updateInstead"
    );

    let head_before = run_git_text(&checkout, &["rev-parse", "HEAD"]);
    let status_before = run_git_text(&checkout, &["status", "--porcelain"]);
    let content_before = fs::read(checkout.join("tracked.txt")).unwrap();
    assert!(err(checkout.to_str().unwrap()).contains("not a bare Git repository"));
    assert_eq!(head_before, run_git_text(&checkout, &["rev-parse", "HEAD"]));
    assert_eq!(
        status_before,
        run_git_text(&checkout, &["status", "--porcelain"])
    );
    assert_eq!(
        content_before,
        fs::read(checkout.join("tracked.txt")).unwrap()
    );
}

#[test]
fn rejects_symlinked_endpoint_and_replacement_after_validation() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first.git");
    let second = temp.path().join("second.git");
    let retired = temp.path().join("retired.git");
    let alias = temp.path().join("alias.git");
    init_bare(&first);
    init_bare(&second);
    symlink(&first, &alias).unwrap();
    assert!(err(alias.to_str().unwrap()).contains("must not be a symlink"));

    let accepted = validate_endpoint(first.to_str().unwrap()).unwrap();
    fs::rename(&first, &retired).unwrap();
    fs::rename(&second, &first).unwrap();
    assert!(accepted.revalidate().is_err());
}

#[test]
fn revalidation_detects_an_ancestor_symlink_retarget() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let parent_a = temp.path().join("parent-a");
    let parent_b = temp.path().join("parent-b");
    let parent_link = temp.path().join("publication-parent");
    fs::create_dir(&parent_a).unwrap();
    fs::create_dir(&parent_b).unwrap();

    let first_receiver = parent_a.join("publication.git");
    let second_receiver = parent_b.join("publication.git");
    init_bare(&first_receiver);
    init_update_instead_checkout(&second_receiver);
    symlink(&parent_a, &parent_link).unwrap();

    let requested_path = parent_link.join("publication.git");
    let accepted = validate_endpoint(requested_path.to_str().unwrap()).unwrap();
    assert_eq!(accepted.path(), first_receiver.canonicalize().unwrap());

    fs::remove_file(&parent_link).unwrap();
    symlink(&parent_b, &parent_link).unwrap();
    assert!(accepted.revalidate().is_err());
}

#[test]
fn rejects_bare_endpoint_with_update_instead_linked_worktree_unchanged() {
    let temp = tempfile::tempdir().unwrap();
    let bare = temp.path().join("publication.git");
    let linked = temp.path().join("linked");
    init_bare_with_checked_out_linked_worktree(temp.path(), &bare, &linked);

    let head_before = run_git_text(&linked, &["rev-parse", "HEAD"]);
    let branch_before = run_git_text(&bare, &["rev-parse", "refs/heads/main"]);
    let status_before = run_git_text(&linked, &["status", "--porcelain"]);
    let content_before = fs::read(linked.join("tracked.txt")).unwrap();
    assert!(err(bare.to_str().unwrap()).contains("linked worktrees"));
    assert_eq!(head_before, run_git_text(&linked, &["rev-parse", "HEAD"]));
    assert_eq!(
        branch_before,
        run_git_text(&bare, &["rev-parse", "refs/heads/main"])
    );
    assert_eq!(
        status_before,
        run_git_text(&linked, &["status", "--porcelain"])
    );
    assert_eq!(
        content_before,
        fs::read(linked.join("tracked.txt")).unwrap()
    );
}
