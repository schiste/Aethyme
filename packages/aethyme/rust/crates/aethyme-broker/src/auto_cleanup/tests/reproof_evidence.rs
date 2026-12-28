//! The evidence an ownership re-proof gathers from disk.

use super::*;

#[cfg(unix)]
#[test]
fn renumber_evidence_requires_a_closed_session_row() {
    let fixture = RenumberFixture::new();
    let mut open = fixture.session.clone();
    open.cleanup_state = SessionCleanupState::Open;
    fixture.assert_refused_by(&open, || {}, || {}, "the session is not closed");
}

#[cfg(unix)]
#[test]
fn renumber_evidence_requires_the_session_row_to_name_the_checkout() {
    let fixture = RenumberFixture::new();
    let mut elsewhere = fixture.session.clone();
    elsewhere.worktree_path = fixture.broker.main_root().to_string_lossy().into_owned();
    fixture.assert_refused_by(
        &elsewhere,
        || {},
        || {},
        "the session row names another path",
    );
}

#[cfg(unix)]
#[test]
fn renumber_evidence_requires_the_broker_worktree_root() {
    let fixture = RenumberFixture::new();
    let marker = fixture
        .path
        .parent()
        .unwrap()
        .join(crate::broker::WORKTREE_ROOT_MARKER);
    let original = std::fs::read(&marker).expect("the fixture root carries its marker");
    fixture.assert_refused_by(
        &fixture.session,
        || std::fs::write(&marker, b"{}").unwrap(),
        || std::fs::write(&marker, &original).unwrap(),
        "the checkout is not under the broker worktree root",
    );
}

#[cfg(unix)]
#[test]
fn renumber_evidence_requires_this_repositorys_common_directory() {
    let mut fixture = RenumberFixture::new();
    let other = fixture.broker.main_root().join(".aethyme");
    let other = std::fs::canonicalize(other).unwrap();
    fixture.saved.git_common_path = other.to_string_lossy().into_owned();
    fixture.current.git_common_path = fixture.saved.git_common_path.clone();
    match fixture.reproof(&fixture.session) {
        Err(ReproofFailure::Refused(reason)) => assert!(
            reason.contains("does not point into this repository"),
            "{reason}"
        ),
        other => panic!("another common directory must be refused: {other:?}"),
    }
}

/// JJ registers a colocated workspace with relative paths.
#[test]
fn a_relative_registration_names_its_checkout_only() {
    let owner = tempfile::tempdir().unwrap();
    let common = owner.path().join("main/.git");
    let admin = common.join("worktrees/linked");
    std::fs::create_dir_all(&admin).unwrap();
    for name in ["linked", "other"] {
        let checkout = owner.path().join(name);
        std::fs::create_dir(&checkout).unwrap();
        std::fs::write(
            checkout.join(".git"),
            "gitdir: ../main/.git/worktrees/linked\n",
        )
        .unwrap();
    }
    std::fs::write(admin.join("gitdir"), "../../../../linked/.git\n").unwrap();

    let names = |name: &str| registration_names_checkout(&common, &admin, &owner.path().join(name));
    assert!(names("linked"));
    assert!(!names("other"));
}

#[cfg(unix)]
#[test]
fn renumber_evidence_requires_a_registration_naming_the_checkout() {
    let fixture = RenumberFixture::new();
    let gitdir = Path::new(&fixture.current.git_admin_path).join("gitdir");
    let original = std::fs::read(&gitdir).unwrap();
    // Prunable: the registration names a `.git` that no longer exists.
    fixture.assert_refused_by(
        &fixture.session,
        || std::fs::write(&gitdir, "/nonexistent/checkout/.git\n").unwrap(),
        || std::fs::write(&gitdir, &original).unwrap(),
        "this repository does not register the checkout",
    );
    // Registered to another checkout's `.git` file.
    let other = fixture
        .broker
        .main_root()
        .parent()
        .unwrap()
        .join("other-checkout");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join(".git"), "gitdir: /nowhere\n").unwrap();
    let other_pointer = other.join(".git");
    fixture.assert_refused_by(
        &fixture.session,
        || {
            std::fs::write(&gitdir, format!("{}\n", other_pointer.display())).unwrap();
        },
        || std::fs::write(&gitdir, &original).unwrap(),
        "this repository does not register the checkout",
    );
}

#[cfg(unix)]
#[test]
fn renumber_evidence_requires_the_checkout_on_the_session_branch() {
    let fixture = RenumberFixture::new();
    let mut renamed = fixture.session.clone();
    renamed.branch = "agent/some-other-branch".into();
    fixture.assert_refused_by(
        &renamed,
        || {},
        || {},
        "the checkout is not on the session branch",
    );
}

#[cfg(unix)]
#[test]
fn renumber_evidence_requires_head_at_the_session_branch_tip() {
    let fixture = RenumberFixture::new();
    // On the branch, but the branch ref no longer resolves.
    let loose = Path::new(&fixture.current.git_common_path)
        .join("refs/heads")
        .join(&fixture.session.branch);
    let aside = loose.with_extension("aside");
    assert!(loose.is_file(), "the fixture branch is a loose ref");
    fixture.assert_refused_by(
        &fixture.session,
        || std::fs::rename(&loose, &aside).unwrap(),
        || std::fs::rename(&aside, &loose).unwrap(),
        "the checkout HEAD is not the session branch tip",
    );
}

#[cfg(unix)]
#[test]
fn renumber_evidence_out_of_time_is_unavailable_not_refused() {
    let fixture = RenumberFixture::new();
    let expired = Some(Instant::now() - Duration::from_millis(1));
    assert!(matches!(
        fixture.broker.renumbered_witness_reproof(
            &fixture.session,
            &fixture.path,
            &fixture.saved,
            &fixture.current,
            expired,
        ),
        Err(ReproofFailure::Unavailable(_))
    ));
}
