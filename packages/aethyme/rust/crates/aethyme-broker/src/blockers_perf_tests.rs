/// Manual Playground benchmark for the session lookup used by resource blockers.
#[test]
#[ignore = "manual performance comparison"]
fn benchmark_resource_owner_fingerprints() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("playground-resource-owners");
    std::fs::create_dir_all(&root).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["commit", "-q", "--allow-empty", "-m", "fixture"],
    ] {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(&root)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
    let storage = crate::test_storage::TestStorage::new();
    let mut broker = storage.open(&root).unwrap();
    for index in 0..18_000 {
        let session = broker
            .store()
            .register_session(&crate::types::NewSession {
                worktree_path: temporary
                    .path()
                    .join(format!("gone/checkout-{index}"))
                    .to_string_lossy()
                    .into_owned(),
                branch: format!("agent/fixture-{index}"),
                origin: crate::SessionOrigin::Adopted,
                task: Some("fixture task ".repeat(7)),
                diff_base: None,
                adoption_base: None,
                adopted_head: None,
                repository_contract: None,
                pid: None,
                command: None,
                log_path: None,
                agent_identity: None,
            })
            .unwrap();
        if index % 200 != 0 {
            broker
                .store()
                .set_session_status(session.id, crate::SessionStatus::Cleaned, None)
                .unwrap();
        }
    }
    let mut measurements = [Vec::new(), Vec::new()];
    let mut expected = None;
    for round in 0..8 {
        for arm in [round % 2, (round + 1) % 2] {
            let start = std::time::Instant::now();
            let mapped = if arm == 0 {
                broker
                    .store()
                    .live_sessions()
                    .unwrap()
                    .into_iter()
                    .chain(broker.store().cleaned_sessions().unwrap())
                    .map(|session| {
                        (
                            super::sha256_text(&session.worktree_path),
                            session.id,
                            session.status,
                        )
                    })
                    .collect::<Vec<_>>()
            } else {
                broker.sessions_by_worktree_fingerprint(false).unwrap()
            };
            measurements[arm].push(start.elapsed().as_micros());
            assert_eq!(mapped.len(), 18_000);
            if let Some(expected) = &expected {
                assert_eq!(&mapped, expected);
            } else {
                expected = Some(mapped);
            }
        }
    }
    eprintln!("resource owner lookup baseline and candidate microseconds: {measurements:?}");
}
