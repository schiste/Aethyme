use crate::proof_lane::locate::{Located, find_lines};

fn digest_of(content: &str, start: u32, end: u32) -> String {
    aethyme_graph_indexer::unit_digest::line_range_digest(content, start, end).unwrap()
}

const BODY: &str = "def f(x):\n    return x - 1\n";

#[test]
fn recorded_lines_win_and_a_single_moved_window_is_accepted() {
    let digest = digest_of(BODY, 1, 2);
    assert_eq!(find_lines(BODY, 1, 2, &digest), Located::At(1, 2));
    let moved = format!("# a\n# b\n{BODY}");
    assert_eq!(find_lines(&moved, 1, 2, &digest), Located::Moved(3, 4));
    assert_eq!(
        find_lines("x = 1\ny = 2\n", 1, 2, &digest),
        Located::Missing
    );
}

#[test]
fn identical_windows_elsewhere_are_ambiguous_and_never_pin_a_symbol() {
    let digest = digest_of(BODY, 1, 2);
    // The original lines were edited; two other windows read the same.
    let content = format!("def f(x):\n    return 0\n{BODY}{BODY}");
    assert_eq!(find_lines(&content, 1, 2, &digest), Located::Ambiguous);
    assert_eq!(Located::Ambiguous.lines(), None);
}
