use super::*;

#[test]
fn scoped_gate_results_require_fresh_exact_evidence() {
    let mut run = GateRunOutcome {
        gate: "knowledge-deterministic-spec".into(),
        run_id: Some(42),
        tree_hash: "tree".into(),
        definition_hash: "def".into(),
        cache_provenance: Some(crate::GateCacheProvenance {
            execution_profile_digest: Some("profile".into()),
            profile_scope: "execution".into(),
        }),
        resource_lease: None,
        managed_cache: None,
        broker_database: None,
        status: crate::GateStatus::Pass,
        failure_class: None,
        cached: false,
        exit_code: Some(0),
        duration_ms: Some(1),
        wait_duration_ms: None,
        first_output_ms: None,
        output_bytes: None,
        log_path: None,
        environment: crate::GateEnvironment::default(),
        host_fault: false,
        environment_text_test_failure: false,
    };
    let class = proof::class(&run.gate).unwrap();
    assert_eq!(proof::judge(&run, "tree", true, true, class), "pass");
    assert_eq!(
        proof::judge(&run, "tree", true, true, "rubric"),
        "review_required"
    );
    assert_eq!(
        proof::judge(&run, "tree", true, false, class),
        "inconclusive"
    );
    assert_eq!(proof::judge(&run, "tree", false, true, class), "mismatch");
    assert_eq!(proof::judge(&run, "rebase", true, true, class), "mismatch");
    run.cached = true;
    assert_eq!(
        proof::judge(&run, "tree", true, true, class),
        "inconclusive"
    );
    run.cached = false;
    run.cache_provenance = None;
    assert_eq!(
        proof::judge(&run, "tree", true, true, class),
        "inconclusive"
    );
    assert_eq!(proof::class("unknown"), None);
}
