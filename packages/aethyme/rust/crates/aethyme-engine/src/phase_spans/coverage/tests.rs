use super::*;

#[test]
fn outcomes() {
    for (input, expected) in [
        ("succeeded", "success"),
        ("skipped", "skip"),
        ("partial", "partial"),
        ("refused", "refusal"),
        ("interrupted", "cancellation"),
        ("timeout", "timeout"),
        ("crash", "crash"),
        ("failed", "failure"),
    ] {
        let end = terminal(input, "");
        assert_eq!(end, expected);
        let sample = counts(50, end, true, 0);
        assert_eq!(
            sample.expected - sample.observed,
            usize::from(end == "crash")
        );
        assert_eq!(sample.open, usize::from(end == "crash"));
    }
    assert_eq!(terminal("environment_failure", "git_timed_out"), "timeout");
}

#[test]
fn missing_slow_phase() {
    assert_eq!(
        counts(10, "success", false, 0),
        Counts {
            expected: 4,
            observed: 2,
            open: 0
        }
    );
    assert_eq!(counts(10, "success", true, 0).observed, 4);
    assert_eq!(counts(9, "success", false, 0).expected, 2);
    assert_eq!(counts(12, "skip", false, 0).expected, 2);
    assert_eq!(counts(12, "cancellation", false, 2).open, 2);
}

#[test]
fn sensitive_labels_are_unknown() {
    for value in [
        "/private/project",
        "alice@example.org",
        "feature/branch",
        "arbitrary content",
    ] {
        assert_eq!(surface(value), "unknown");
        assert_eq!(terminal(value, value), "unknown");
        assert_eq!(surface(&format!("graph.{value}")), "discovery");
    }
    for (command, label) in [
        ("explore", "discovery"),
        ("main-graph.build", "indexing"),
        ("task.scope", "context"),
        ("graph.refresh", "graph_updates"),
        ("status", "coordination"),
        ("review.run", "reviews"),
        ("facts", "evidence"),
        ("cleanup", "cleanup"),
        ("hook.Stop", "client_delivery"),
    ] {
        assert_eq!(surface(command), label);
    }
}

#[test]
fn constrained_cost() {
    let mut total = 0;
    for _ in 0..100_000 {
        let command = std::hint::black_box("explore");
        let end = terminal(std::hint::black_box("succeeded"), "");
        total += std::hint::black_box((surface(command), counts(100, end, true, 0)))
            .1
            .observed;
    }
    assert_eq!(total, 400_000);
}
