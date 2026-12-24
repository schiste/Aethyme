use super::*;

#[test]
fn path_errors_quote_the_path_even_when_it_is_not_utf8() {
    let error = SourceSnapshotError::DuplicatePath {
        path: vec![b'a', 0xFF],
    };
    assert_eq!(error.to_string(), "duplicate source path \"a\u{FFFD}\"");
}
