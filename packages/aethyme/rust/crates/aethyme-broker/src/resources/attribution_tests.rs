use super::*;

/// The time a wrapped command and its cleanup run is the command's child
/// time, not unexplained broker time.
#[test]
fn a_supervised_command_and_its_cleanup_are_child_time() {
    let dir = tempfile::tempdir().unwrap();
    let mut coordinator = HostResourceCoordinator::open(&dir.path().join("h.db")).unwrap();
    let request = HostResourceRequest {
        schema_version: 1,
        request_id: "attribution".into(),
        repository: "owner/repo".into(),
        worktree_fingerprint: "abc".into(),
        run_id: "run-attribution".into(),
        ttl_seconds: 60,
        holder_pid: Some(std::process::id()),
        resources: vec![HostResourceRequirement {
            key: "database".into(),
            resource: HostResourceKind::ExclusiveKey {
                name: "attribution".into(),
            },
        }],
    };
    let recorder = crate::phase_telemetry::Recorder::default();
    let started = std::time::Instant::now();
    {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        coordinator
            .run_supervised_with_environment_observed(
                &request,
                std::time::Duration::ZERO,
                &["sh".into(), "-c".into(), "sleep 0.4".into()],
                Some("sleep 0.4"),
                dir.path(),
                |_| Ok(BTreeMap::new()),
                |_| {},
                |_, _| {},
            )
            .unwrap();
    }
    let costs = recorder.attribution(started, std::time::Instant::now());
    assert!(
        costs["child_command_ms"].as_u64().unwrap() >= 800,
        "{costs}"
    );
    let counts = recorder.totals().1;
    for phase in [
        "resource_acquisition",
        "child_execution",
        "cleanup_execution",
    ] {
        assert_eq!(counts.get(phase), Some(&1), "{phase}: {counts:?}");
    }
}
