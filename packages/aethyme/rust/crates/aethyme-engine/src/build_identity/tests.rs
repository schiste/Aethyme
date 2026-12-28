use super::*;

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[test]
fn the_banner_identity_keeps_its_format() {
    let identity = |revision: &str, commit: &str| {
        BuildIdentity {
            revision: revision.into(),
            commit: commit.into(),
        }
        .to_string()
    };
    assert_eq!(
        identity("abc-dirty", "abc"),
        format!("{VERSION} (build_revision=abc-dirty build_commit=abc)")
    );
    assert_eq!(
        identity("", ""),
        format!("{VERSION} (build_commit=unknown)")
    );
}

#[test]
fn an_unregistered_identity_is_stable_in_its_process_and_matches_no_other() {
    assert_eq!(current(), current());
    assert!(current().revision.starts_with("unregistered-"));
    assert!(
        current()
            .revision
            .contains(&format!("-{}-", std::process::id()))
    );
    assert_eq!(current().commit, current().revision);
}

#[test]
fn a_program_that_installed_nothing_is_not_an_aethyme_program() {
    assert!(!is_installed());
    let _ = current();
    assert!(!is_installed(), "reading the identity installs none");
}

#[test]
#[should_panic(expected = "installed once, before its first use")]
fn installing_after_the_first_use_is_refused() {
    let _ = current();
    install("late", "late");
}
