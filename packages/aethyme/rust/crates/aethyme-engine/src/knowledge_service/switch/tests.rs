use super::*;

#[test]
fn an_unset_variable_follows_the_repository_setting() {
    assert!(!resolve(None, || false));
    assert!(resolve(None, || true));
}

#[test]
fn an_explicit_value_wins_in_both_directions_without_reading_the_setting() {
    assert!(resolve(Some(OsStr::new("1")), || unreachable!()));
    for off in ["0", "", "true"] {
        assert!(!resolve(Some(OsStr::new(off)), || unreachable!()), "{off}");
    }
}
