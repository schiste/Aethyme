//! When an unattended pass is admitted, skipped or postponed.

use super::*;

#[test]
fn coalesced_requests_are_counted_once_per_run() {
    let root = tempfile::tempdir().unwrap();
    let (_storage, mut broker) = pacing_fixture_broker(root.path());
    assert_eq!(broker.take_coalesced_artifact_worker_requests().unwrap(), 0);
    for _ in 0..3 {
        broker.record_coalesced_artifact_worker_request().unwrap();
    }
    assert_eq!(broker.take_coalesced_artifact_worker_requests().unwrap(), 3);
    assert_eq!(broker.take_coalesced_artifact_worker_requests().unwrap(), 0);
}

fn idle_last_pass(broker: &Broker, ended_ms: i64) {
    let fingerprint = broker.pass_pacing_fingerprint().expect("fingerprint");
    pass_pacing::write_last_pass(
        broker.store_ref(),
        &pass_pacing::LastPass {
            ended_ms,
            acted: false,
            fingerprint,
        },
    );
}

fn admission_counters(broker: &mut Broker, root: &Path) -> std::collections::BTreeMap<String, u64> {
    let recorder = crate::phase_telemetry::Recorder::default();
    let installed = crate::phase_telemetry::install(recorder.clone());
    broker.admit_artifact_sweep_worker(root, false).unwrap();
    drop(installed);
    recorder
        .totals()
        .1
        .iter()
        .map(|(name, count)| (name.to_string(), *count))
        .collect()
}

#[test]
fn an_idle_unattended_pass_inside_the_window_is_skipped() {
    let root = tempfile::tempdir().unwrap();
    let (_storage, mut broker) = pacing_fixture_broker(root.path());
    // The first admission claims the one-shot main-checkout sync slot,
    // which is a hard trigger; the next one has only soft lanes due.
    admission_counters(&mut broker, root.path());
    idle_last_pass(&broker, now_ms());
    let counters = admission_counters(&mut broker, root.path());
    assert_eq!(
        counters.get("gc_pass_pacing_skipped_idle_window"),
        Some(&1),
        "{counters:?}"
    );
    assert!(!counters.contains_key("gc_pass_pacing_ran_new_work"));
    assert!(!counters.contains_key("worker_admission_launch"));
}

#[test]
fn new_work_since_the_last_pass_is_admitted_immediately() {
    let root = tempfile::tempdir().unwrap();
    let (_storage, mut broker) = pacing_fixture_broker(root.path());
    admission_counters(&mut broker, root.path());
    idle_last_pass(&broker, now_ms());
    // A closed session or a trashed checkout asks for a retirement run.
    std::thread::sleep(Duration::from_millis(2));
    broker.request_checkout_retirement_run();
    let counters = admission_counters(&mut broker, root.path());
    assert_eq!(
        counters.get("gc_pass_pacing_ran_new_work"),
        Some(&1),
        "{counters:?}"
    );
    assert!(!counters.contains_key("gc_pass_pacing_skipped_idle_window"));
}

#[test]
fn an_idle_pass_older_than_the_window_is_admitted() {
    let root = tempfile::tempdir().unwrap();
    let (_storage, mut broker) = pacing_fixture_broker(root.path());
    admission_counters(&mut broker, root.path());
    idle_last_pass(&broker, now_ms() - pass_pacing::IDLE_WINDOW_MS - 1);
    let counters = admission_counters(&mut broker, root.path());
    assert_eq!(
        counters.get("gc_pass_pacing_ran_window_elapsed"),
        Some(&1),
        "{counters:?}"
    );
}

/// A worker started from a sandbox can close no session, so a sandboxed
/// command leaves it to another one, for a bounded time.
#[test]
fn a_sandboxed_command_leaves_the_worker_to_an_unsandboxed_one_for_a_while() {
    const LEFT: &str = "worker_admission_left_to_unsandboxed";
    let root = tempfile::tempdir().unwrap();
    let (_storage, mut broker) = pacing_fixture_broker(root.path());
    admission_counters(&mut broker, root.path());
    idle_last_pass(&broker, now_ms());
    std::thread::sleep(Duration::from_millis(2));
    broker.request_checkout_retirement_run();

    let wait_from = |broker: &Broker, age_ms: i64| {
        broker
            .store_ref()
            .meta_set(SANDBOXED_WORKER_WAIT_KEY, &(now_ms() - age_ms).to_string())
            .unwrap();
    };
    {
        let _sandboxed = crate::sandbox_context::SandboxedOverride::set(true);
        let counters = admission_counters(&mut broker, root.path());
        assert_eq!(counters.get(LEFT), Some(&1), "{counters:?}");
        assert!(!counters.contains_key("worker_admission_launch"));
        let since = broker
            .sandboxed_worker_wait()
            .expect("the wait is recorded");
        admission_counters(&mut broker, root.path());
        assert_eq!(broker.sandboxed_worker_wait(), Some(since), "one wait");

        // Nobody came: the sandboxed command starts it after all.
        wait_from(&broker, SANDBOXED_WORKER_WAIT_MS + 1_000);
        let counters = admission_counters(&mut broker, root.path());
        assert!(!counters.contains_key(LEFT), "{counters:?}");
        assert!(counters.contains_key("worker_admission_launch"));

        // Also when sandboxed commands are hours apart.
        wait_from(&broker, 20 * SANDBOXED_WORKER_WAIT_MS);
        assert!(!admission_counters(&mut broker, root.path()).contains_key(LEFT));

        // A wait from a later clock starts over.
        wait_from(&broker, -SANDBOXED_WORKER_WAIT_MS);
        assert!(admission_counters(&mut broker, root.path()).contains_key(LEFT));
    }
    let counters = admission_counters(&mut broker, root.path());
    assert!(!counters.contains_key(LEFT), "{counters:?}");
    assert!(counters.contains_key("worker_admission_launch"));
}

#[test]
fn an_empty_trigger_list_is_never_paced() {
    let root = tempfile::tempdir().unwrap();
    let (_storage, broker) = pacing_fixture_broker(root.path());
    idle_last_pass(&broker, now_ms());
    assert!(!broker.unattended_pass_paced(&[]));
    assert!(broker.unattended_pass_paced(&["compact"]));
}

#[test]
fn every_admission_due_flag_has_a_trigger_name() {
    let none = AdmissionDue::default();
    assert!(none.triggers().is_empty());
    let single = [
        AdmissionDue {
            pressure_request: true,
            ..none
        },
        AdmissionDue {
            artifact_due: true,
            ..none
        },
        AdmissionDue {
            checkout_cleanup_due: true,
            ..none
        },
        AdmissionDue {
            session_retirement_due: true,
            ..none
        },
        AdmissionDue {
            compact_due: true,
            ..none
        },
        AdmissionDue {
            removal_trigger: Some(CheckoutRemovalTrigger::Pressure),
            ..none
        },
        AdmissionDue {
            removal_trigger: Some(CheckoutRemovalTrigger::Steady),
            ..none
        },
        AdmissionDue {
            measurement_due: true,
            ..none
        },
        AdmissionDue {
            checkout_retirement_due: true,
            ..none
        },
        AdmissionDue {
            main_checkout_sync_due: true,
            ..none
        },
    ];
    for due in single {
        let triggers = due.triggers();
        assert_eq!(triggers.len(), 1, "{due:?}");
        assert!(pass_pacing::trigger_counter(triggers[0]).is_some());
    }
}

#[test]
fn an_explicit_request_is_never_paced() {
    let root = tempfile::tempdir().unwrap();
    let (_storage, mut broker) = pacing_fixture_broker(root.path());
    admission_counters(&mut broker, root.path());
    idle_last_pass(&broker, now_ms());
    // A pressure recovery request (the explicit lane) bypasses pacing.
    let recorder = crate::phase_telemetry::Recorder::default();
    let installed = crate::phase_telemetry::install(recorder.clone());
    broker
        .admit_artifact_sweep_worker(root.path(), true)
        .unwrap();
    drop(installed);
    let totals = recorder.totals().1;
    assert_eq!(totals.get("gc_pass_pacing_bypassed_hard_trigger"), Some(&1));
    assert!(!totals.contains_key("gc_pass_pacing_skipped_idle_window"));
    assert!(!pass_pacing::is_hard_trigger("compact"));
    assert!(
        broker.unattended_pass_paced(&["retirement_timer"]),
        "soft lanes alone are paced"
    );
    assert!(
        !broker.unattended_pass_paced(&["retirement_timer", "checkout_cleanup"]),
        "an explicit cleanup request is not"
    );
}

#[test]
fn pacing_summary_is_attached_to_the_last_sweep_report() {
    let root = tempfile::tempdir().unwrap();
    let (_storage, mut broker) = pacing_fixture_broker(root.path());
    broker
        .persist_last_artifact_sweep_report(
            1,
            ArtifactSweepScope::AutomaticContinuation,
            &ArtifactSweepOutcome::no_work(true, None),
        )
        .unwrap();
    // Foreground: no pacer, nothing recorded, nothing attached.
    broker.persist_unattended_pacing_summary();
    let report = broker.last_artifact_sweep_report().unwrap().unwrap();
    assert!(report.unattended_pacing.is_none());
    let encoded = serde_json::to_value(&report).unwrap();
    assert!(encoded.get("unattended_pacing").is_none());

    let scope = unattended_pacing::install(unattended_pacing::UnattendedPacer::new(
        unattended_pacing::UnlinkRate::Unlimited,
        Box::new(unattended_pacing::FakeClock::new()),
        Box::new(unattended_pacing::Scripted {
            samples: vec![unattended_pacing::PressureSample::default()],
            reads: Default::default(),
        }),
    ));
    unattended_pacing::record_priority(BackgroundPriority {
        cpu_lowered: true,
        io_lowered: false,
    });
    broker.persist_unattended_pacing_summary();
    drop(scope);
    let report = broker.last_artifact_sweep_report().unwrap().unwrap();
    let pacing = report.unattended_pacing.unwrap();
    assert!(pacing.priority.cpu_lowered);
    assert!(!pacing.priority.io_lowered);
    assert_eq!(pacing.unlinks_per_second_limit, None);
    // The persisted sweep report itself keeps the shape older binaries
    // parse with `deny_unknown_fields`.
    let namespace = broker.artifact_sweep_namespace().unwrap().to_string();
    let stored = broker
        .store()
        .meta_get(&scoped_artifact_sweep_key(
            &namespace,
            ARTIFACT_SWEEP_LAST_REPORT_KEY,
        ))
        .unwrap()
        .unwrap();
    assert!(!stored.contains("unattended_pacing"));
}
