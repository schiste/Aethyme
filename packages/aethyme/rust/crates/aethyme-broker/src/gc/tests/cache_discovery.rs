//! Which directories count as build caches.

use super::*;

/// Pool directories Git cannot find a checkout in get Git's verdict
/// without a Git probe; the live checkout and paths inside it do not
/// change.
#[cfg(unix)]
#[test]
fn pool_directories_git_cannot_read_are_judged_without_a_probe() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "fixture\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-qm", "fixture"]);
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(root).unwrap();
    let session = broker.start_worktree("ownership fixture", None).unwrap();
    let worktree = PathBuf::from(&session.worktree_path)
        .canonicalize()
        .unwrap();
    let pool = worktree.parent().unwrap().to_path_buf();
    if GitRepo::discover(&pool).is_ok() {
        // The fixture pool sits inside some checkout; nothing under it
        // is outside every repository.
        return;
    }
    let common = GitRepo::discover(root).unwrap().git_common_dir().unwrap();
    let stripped = pool.join("stripped-checkout");
    std::fs::create_dir(&stripped).unwrap();
    std::fs::write(stripped.join("left-behind.txt"), "kept\n").unwrap();
    let ours = pool.join("dangling-ours");
    std::fs::create_dir(&ours).unwrap();
    std::fs::write(
        ours.join(".git"),
        format!(
            "gitdir: {}\n",
            common.join("worktrees/dangling-ours").display()
        ),
    )
    .unwrap();
    let theirs = pool.join("dangling-theirs");
    std::fs::create_dir(&theirs).unwrap();
    std::fs::write(
        theirs.join(".git"),
        format!(
            "gitdir: {}\n",
            pool.join("elsewhere/.git/worktrees/dangling-theirs")
                .display()
        ),
    )
    .unwrap();
    // Git's own answer for each is an error, which the ownership check
    // turns into the verdicts asserted below.
    for path in [&stripped, &ours, &theirs] {
        assert!(GitRepo::worktree_common_dir(path).is_err());
    }

    let recorder = crate::phase_telemetry::Recorder::default();
    let _installed = crate::phase_telemetry::install(recorder.clone());
    let count = |name: &str| recorder.totals().1.get(name).copied().unwrap_or(0);
    assert!(matches!(
        broker.is_broker_owned_worktree_checked(&session, &stripped),
        Err(crate::GitError::NotARepository { .. })
    ));
    assert!(!broker.is_broker_owned_worktree(&session, &stripped));
    assert!(
        broker
            .is_broker_owned_worktree_checked(&session, &ours)
            .unwrap(),
        "an orphan of this repository is still recognised from its pointer"
    );
    assert!(
        broker
            .is_broker_owned_worktree_checked(&session, &theirs)
            .is_err()
    );
    assert_eq!(count("worktree_common_dir_probe"), 0, "no Git was needed");
    assert_eq!(count("worktree_common_dir_no_git_entry"), 2);
    assert_eq!(count("worktree_common_dir_dangling_pointer"), 2);

    // The live checkout is still answered by its registration or Git,
    // and a directory inside it is never taken for a pool entry.
    assert!(
        broker
            .is_broker_owned_worktree_checked(&session, &worktree)
            .unwrap()
    );
    let nested = worktree.join("nested");
    std::fs::create_dir(&nested).unwrap();
    assert!(
        !broker
            .is_broker_owned_worktree_checked(&session, &nested)
            .unwrap()
    );
    assert_eq!(count("worktree_common_dir_no_git_entry"), 2);
    assert_eq!(count("worktree_common_dir_dangling_pointer"), 2);
}

/// (c) for a reused directory: a finished session's row can point at a
/// checkout a new live session has since adopted. Its build output is the
/// live session's then, however old the finished row is.
#[test]
fn a_worktree_a_live_session_works_in_is_never_a_build_cache_source() {
    let tmp = tempfile::tempdir().unwrap();
    let finished = dir(tmp.path(), "worktrees/finished");
    let nested_live = dir(tmp.path(), "worktrees/finished/nested");
    let sibling = dir(tmp.path(), "worktrees/other");
    assert!(overlaps_live_worktree(
        &finished,
        std::slice::from_ref(&finished)
    ));
    assert!(overlaps_live_worktree(
        &finished,
        std::slice::from_ref(&nested_live)
    ));
    // Resolved once for many roots, a live path spelled through a link
    // still shelters the folder it names.
    let link = tmp.path().join("link");
    std::os::unix::fs::symlink(tmp.path().join("worktrees"), &link).unwrap();
    let live = canonical_worktrees(&[link.join("finished/nested")]);
    assert!(overlaps_canonical_worktrees(&finished, &live));
    assert!(!overlaps_canonical_worktrees(&sibling, &live));
    assert!(!overlaps_live_worktree(&finished, &[sibling]));
    // A session adopted at an enclosing checkout does not shelter the
    // separate checkouts beneath it.
    assert!(!overlaps_live_worktree(
        &finished,
        &[tmp.path().to_path_buf()]
    ));
}

#[test]
fn build_directories_need_a_witness_before_they_are_reclaimable() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    // A cargo target directory is only recognised once cargo has stamped it.
    let target = dir(root, "rust/target");
    assert!(artifact_witness_for(&target).is_none());
    std::fs::write(target.join("CACHEDIR.TAG"), "Signature\n").unwrap();
    assert!(artifact_witness_for(&target).is_some());

    // An empty node_modules holds nothing worth reclaiming.
    let modules = dir(root, "web/node_modules");
    assert!(artifact_witness_for(&modules).is_none());
    dir(root, "web/node_modules/left-pad");
    assert!(artifact_witness_for(&modules).is_some());

    // A source directory that merely shares the name is never a candidate.
    let source = dir(root, "src/target");
    std::fs::write(source.join("main.rs"), "fn main() {}\n").unwrap();
    assert!(artifact_witness_for(&source).is_none());
}

#[test]
fn python_environments_and_pnpm_stores_are_witnessed_build_caches() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    let venv = dir(root, "backend/.venv");
    std::fs::write(venv.join("notes.txt"), "not a venv\n").unwrap();
    assert!(artifact_witness_for(&venv).is_none());
    std::fs::write(venv.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
    assert!(artifact_witness_for(&venv).is_some());

    let store = dir(root, ".pnpm-store");
    assert!(artifact_witness_for(&store).is_none());
    dir(root, ".pnpm-store/v10");
    assert!(artifact_witness_for(&store).is_some());
}

/// `build` and `dist` are in the shared catalog, but only reviewed paths
/// act on them: a non-empty directory is no evidence of build output.
#[test]
fn reviewed_only_names_never_classify_for_the_unattended_lane() {
    let tmp = tempfile::tempdir().unwrap();
    for name in ["build", "dist"] {
        let path = dir(tmp.path(), name);
        std::fs::write(path.join("index.js"), "x\n").unwrap();
        assert!(artifact_witness_for(&path).is_none(), "{name}");
        assert!(!is_known_artifact_name(name, &[]), "{name}");
    }
}

#[test]
fn configured_source_and_control_names_are_never_artifacts() {
    let tmp = tempfile::tempdir().unwrap();
    let source = dir(tmp.path(), "src");
    std::fs::write(source.join("main.rs"), "fn main() {}\n").unwrap();

    assert!(
        artifact_witness_for_with_extras(&source, &["src".into()]).is_none(),
        "configured source roots must not become deletion candidates"
    );
}

#[test]
fn collection_skips_git_metadata_and_never_descends_into_a_match() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    let target = dir(root, "rust/target");
    std::fs::write(target.join("CACHEDIR.TAG"), "Signature\n").unwrap();
    // A nested match inside an outer match must not be reported twice.
    let nested = dir(root, "rust/target/debug/node_modules");
    dir(root, "rust/target/debug/node_modules/pkg");
    assert!(artifact_witness_for(&nested).is_some());

    // Git metadata is never treated as a build cache.
    let git_target = dir(root, ".git/target");
    std::fs::write(git_target.join("CACHEDIR.TAG"), "Signature\n").unwrap();

    let mut found = Vec::new();
    collect_artifact_dirs(root, root, 0, &mut found);
    assert_eq!(found, vec![target]);
}

#[test]
fn collection_is_depth_bounded() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let deep = "a/b/c/d/e/f/g/h/target";
    let target = dir(root, deep);
    std::fs::write(target.join("CACHEDIR.TAG"), "Signature\n").unwrap();

    let mut found = Vec::new();
    collect_artifact_dirs(root, root, 0, &mut found);
    assert!(
        found.is_empty(),
        "a directory below the scan depth must stay untouched: {found:?}"
    );
    let bounded = collect_artifact_dirs_bounded(
        root,
        &[],
        Instant::now() + Duration::from_secs(1),
        ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
    );
    assert!(
        !bounded.complete,
        "a depth cap must not be reported as a complete cache lap"
    );
}

#[test]
fn a_too_deep_subtree_does_not_hide_a_shallow_build_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    // Deep siblings at both levels above the cache: read-directory order
    // decides which is visited first, so the old abort-on-depth walk
    // found the cache only when it happened to precede every chain.
    for parent in ["", "workspace/"] {
        for index in 0..8 {
            dir(root, &format!("{parent}deep-{index}/a/b/c/d/e/f/g"));
        }
    }
    let target = dir(root, "workspace/target");
    std::fs::write(target.join("CACHEDIR.TAG"), "Signature\n").unwrap();

    let discovery = collect_artifact_dirs_bounded(
        root,
        &[],
        Instant::now() + Duration::from_secs(5),
        ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
    );

    assert_eq!(discovery.classified, vec![target]);
    assert!(
        !discovery.complete,
        "the skipped deep subtrees still keep the lap open"
    );
}

#[test]
fn witnessed_ignored_roots_are_found_without_walking_to_them() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let target = dir(root, "a/b/c/d/e/f/g/target");
    std::fs::write(target.join("CACHEDIR.TAG"), "Signature\n").unwrap();
    let unmarked = dir(root, "scratch/target");
    let opaque = BTreeSet::from([target.clone(), unmarked]);

    let discovery = collect_artifact_dirs_bounded_with_opaque_ignored_roots(
        root,
        &[],
        &opaque,
        Instant::now() + Duration::from_secs(5),
        ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
    );

    assert_eq!(
        discovery.classified,
        vec![target],
        "only the witnessed ignored root is a candidate"
    );
}

#[test]
fn bounded_collection_reports_wide_tree_exhaustion_as_incomplete() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for index in 0..32 {
        dir(root, &format!("wide-{index:02}"));
    }

    let discovery =
        collect_artifact_dirs_bounded(root, &[], Instant::now() + Duration::from_secs(1), 7);

    assert!(
        !discovery.complete,
        "unvisited siblings must keep the lap open"
    );
    assert_eq!(discovery.entries_examined, 7);
}

#[test]
fn bounded_collection_reports_an_expired_deadline_as_incomplete() {
    let tmp = tempfile::tempdir().unwrap();
    dir(tmp.path(), "workspace");

    let discovery = collect_artifact_dirs_bounded(
        tmp.path(),
        &[],
        Instant::now() - Duration::from_millis(1),
        ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
    );

    assert!(!discovery.complete);
    assert_eq!(discovery.entries_examined, 0);
}

#[test]
fn symlinked_build_directories_are_never_followed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let real = dir(root, "elsewhere/target");
    std::fs::write(real.join("CACHEDIR.TAG"), "Signature\n").unwrap();

    let worktree = dir(root, "worktree");
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("elsewhere"), worktree.join("linked")).unwrap();

    // A symlinked entry inside the tree is never descended into, so the
    // build directory it points at stays untouched.
    let mut found = Vec::new();
    collect_artifact_dirs(&worktree, &worktree, 0, &mut found);
    assert!(found.is_empty(), "symlinked entries must not be scanned");

    // A symlinked worktree root is rejected one layer up, by the guard
    // every caller applies before scanning.
    #[cfg(unix)]
    {
        let linked_root = root.join("linked-root");
        std::os::unix::fs::symlink(root.join("elsewhere"), &linked_root).unwrap();
        assert!(!is_real_directory(&linked_root));
    }
}
