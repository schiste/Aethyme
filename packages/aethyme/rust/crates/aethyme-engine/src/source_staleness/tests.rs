use super::*;

fn stale() -> Staleness {
    Staleness {
        head: "a".repeat(40),
        reference: "aethyme/integration".to_string(),
        behind: 3,
        linked_worktree: false,
        suggestion: "read elsewhere".to_string(),
    }
}

// Exercise the graph-backed answer fields as well as the compact rendering.
#[test]
fn a_stale_tree_withdraws_an_answer_marked_safe() {
    let mut answer = json!({
        "safe_to_use_as_answer": true,
        "safe_to_use_as_navigation": true,
        "trust_policy": {"safe_to_use_as_answer": true, "trust_policy": "answer_candidate"},
        "observability": {
            "readiness": {"status": "answer_safe", "fresh_enough": true,
                "answer_safe_by_evidence": true, "answer_safe_after_observability": true,
                "navigation_only_after_observability": false},
            "answer_safety": {"mode": "answer_safe", "trust_policy": "answer_candidate",
                "answer_safe_by_evidence": true, "answer_safe_after_observability": true,
                "navigation_only_after_observability": false}
        },
    });
    stale().apply(&mut answer);
    assert_eq!(answer["safe_to_use_as_answer"], false);
    assert_eq!(answer["trust_policy"]["safe_to_use_as_answer"], false);
    let obs = &answer["observability"];
    assert_eq!(obs["readiness"]["status"], "navigation_only");
    assert_eq!(obs["readiness"]["fresh_enough"], false);
    assert_eq!(obs["answer_safety"]["mode"], "navigation_only");
    for key in ["readiness", "answer_safety"] {
        assert_eq!(obs[key]["answer_safe_by_evidence"], false);
        assert_eq!(obs[key]["answer_safe_after_observability"], false);
        assert_eq!(obs[key]["navigation_only_after_observability"], true);
    }
    let repo = tempfile::tempdir().unwrap();
    let brief = crate::explore_brief::render(repo.path(), &answer);
    assert!(brief.contains("readiness=navigation_only"), "{brief}");
    assert!(brief.contains("trust=needs_verification"), "{brief}");
    assert_eq!(answer["source_staleness"]["behind"], 3);
    assert_eq!(
        answer["source_staleness"]["reference"],
        "aethyme/integration"
    );
}

#[test]
fn suggestions_quote_reference_names() {
    assert_eq!(shell_quote("origin/main"), "origin/main");
    assert_eq!(shell_quote("it's $(x)"), "'it'\\''s $(x)'");
}

#[test]
fn staleness_neither_grants_navigation_nor_changes_source_search_coverage() {
    let mut answer = json!({
        "safe_to_use_as_navigation": false,
        "observability": {"readiness": {"status":"answer_safe", "answer_safe_after_observability": true}}
    });
    stale().apply(&mut answer);
    assert_eq!(answer["observability"]["readiness"]["status"], "degraded");
    assert_eq!(answer["safe_to_use_as_navigation"], false);

    let search = json!({"status":"ready", "mode":"bounded_content_search"});
    let mut answer = json!({"observability":{"readiness":search}});
    stale().apply(&mut answer);
    assert_eq!(answer["observability"]["readiness"], search);
    assert!(answer["observability"].get("answer_safety").is_none());
}
