//! Advisory gate-policy diagnostics and disposable runtime probes.
//!
//! Findings never alter gate selection or execution. Every heuristic carries
//! explicit confidence and bounded, redacted evidence so callers can review
//! the recommendation without exposing executable command text.

use crate::Gate;
use std::collections::BTreeMap;

mod commands;
mod findings;
mod identifiers;
mod inspect;
mod pipelines;
mod ports;
mod probe;
mod probe_findings;
mod probe_state;
mod probe_types;
mod report_types;
mod resources;
mod sources;
mod static_checks;

use commands::command_needs_isolation;
use commands::is_repository_wide;
use commands::service_family;
use findings::finding;
use findings::nested_verification_slot_finding;
use identifiers::BROKER_VALUE_PREFIXES;
use identifiers::fixed_shared_name;
use identifiers::inside_quotes;
use identifiers::is_name_byte;
pub use inspect::inspect_gate_quality;
use pipelines::contains_pipeline;
use pipelines::equivalence_key;
use pipelines::masks_exit_status;
use ports::hardcoded_port;
pub use probe::probe_gate_quality;
use probe_findings::add_probe_mutation_findings;
use probe_findings::parse_doctor_gates;
use probe_findings::trigger_matches;
use probe_state::capture_probe_state;
pub use probe_types::GateDiagnostic;
pub use probe_types::GateDiagnosticConfidence;
pub use probe_types::GateDiagnosticSeverity;
pub use probe_types::GateDoctorError;
pub use probe_types::GateProbeMutations;
pub use probe_types::GateProbeOutcome;
pub use probe_types::GateProbeWorktree;
pub use report_types::GateDiagnosticId;
pub use report_types::GateDoctorGate;
pub use report_types::GateDoctorReport;
pub use report_types::GateProbeReport;
use resources::fixed_resource_identifier;
use resources::port_digits;
use resources::shared_writable_cache;
use resources::tied_to_main;
use sources::is_source_path;
pub(crate) use sources::sort_findings;
use sources::source_area;
pub use static_checks::static_gate_diagnostics;

/// A hardcoded port must be detected whichever shape it takes: the two dev-server
/// ports the previous substring check missed, the forms it did catch, and the
/// broker-provided spellings that must stay silent.
#[cfg(test)]
mod port_detection {
    /// Run a command through the same entry point `gates doctor` uses, so a
    /// test cannot pass on an input production never sees (the inspection
    /// lowercases nothing it must not, and these spellings reach it verbatim).
    fn detect(command: &str) -> bool {
        let gates = crate::parse_gates(&format!(
            "[[gate]]\nname = \"g\"\ncommand = '''{command}'''\ncost = 1\ntriggers = [\"**\"]\ntimeout_seconds = 60\n"
        ))
        .unwrap();
        super::static_gate_diagnostics(&gates)
            .iter()
            .any(|finding| finding.id == super::GateDiagnosticId::FixedResourceIdentifier)
    }

    /// An image tag is a version, not a port: `postgres:16` and `node:20` name
    /// what to run, and gates that start containers are exactly where this
    /// detector looks, so it must not fire on every one of them.
    #[test]
    fn an_image_tag_is_not_a_port() {
        for command in [
            r#"docker run --rm postgres:16 pg_isready"#,
            r#"docker run --rm node:20-alpine npm test"#,
            r#"docker pull ghcr.io/acme/app:1234"#,
        ] {
            assert!(!detect(command), "an image tag is not a port: {command}");
        }
    }

    /// `port=` must end an identifier that names a port, not any word that
    /// happens to end in those letters.
    #[test]
    fn a_word_ending_in_port_is_not_a_port_variable() {
        for command in [r#"SUPPORT=1234 make check"#, r#"make REPORT=2024 summary"#] {
            assert!(!detect(command), "not a port variable: {command}");
        }
    }

    #[test]
    fn common_hardcoded_ports_are_detected() {
        for command in [
            // The two the previous substring check missed entirely.
            r#"npm run dev -- --port 3000"#,
            r#"PORT=8080 npm start"#,
            r#"curl http://localhost:3000/health"#,
            r#"docker run -p 5432:5432 postgres"#,
            // Previously detected; must stay detected.
            r#"PGPORT=5432 psql"#,
            r#"postgres --port 5432"#,
            r#"POSTGRES_PORT=5432 pg_ctl start"#,
        ] {
            assert!(
                detect(command),
                "a hardcoded port must be flagged: {command}"
            );
        }
    }

    /// A port published by the broker must not be reported, even when the same
    /// command names a fixed *container-side* port alongside it: that half
    /// describes the image, not what this host binds.
    #[test]
    fn broker_provided_ports_are_not_flagged() {
        for command in [
            r#"TEST_URL=postgres://localhost:$AETHYME_RESOURCE_PGPORT/db npm test"#,
            r#"PORT=$AETHYME_RESOURCE_PGPORT npm start"#,
            r#"psql --port $AETHYME_RESOURCE_PGPORT"#,
            r#"docker run -p $AETHYME_RESOURCE_PGPORT:5432 postgres"#,
        ] {
            assert!(
                !detect(command),
                "a broker-provided port must not be flagged: {command}"
            );
        }
    }

    /// A non-default port is still a hardcoded port: `--port 15432` collides
    /// across worktrees exactly as `--port 5432` does. The old substring check
    /// did not see it at all, because it only looked for `5432`.
    #[test]
    fn a_non_default_port_is_still_a_hardcoded_port() {
        for command in [
            r#"psql --port 15432"#,
            r#"curl http://localhost:15432/health"#,
        ] {
            assert!(
                detect(command),
                "a non-default hardcoded port is the same defect: {command}"
            );
        }
    }

    /// Text that names digits without configuring a listener must stay clean. A
    /// detector that cries wolf on a healthy gate gets ignored, which is worse
    /// than not shipping it.
    #[test]
    fn text_that_merely_contains_digits_is_not_a_port() {
        for command in [
            // Fixtures and assertions, not listeners.
            r#"test -f fixtures/expected-3000.json"#,
            r#"grep -c ':5432' expected.txt"#,
            // A feature name, not a port.
            r#"cargo test --features port-3000-compat"#,
            // A bare `scheme://` colon, and a ratio in prose.
            r#"curl -sS http://localhost/health"#,
            r#"test $((3000 / 2)) -eq 1500"#,
        ] {
            assert!(
                !detect(command),
                "text naming digits is not a hardcoded port: {command}"
            );
        }
    }

    /// `-p` is deliberately not read as a port flag: `cargo -p`, `docker
    /// publish -p` and `pgrep -p` all use it for something else.
    #[test]
    fn an_overloaded_short_flag_is_not_a_port() {
        for command in [
            r#"cargo test -p aethyme-broker"#,
            r#"cargo publish -p aethyme-cli --dry-run"#,
        ] {
            assert!(
                !detect(command),
                "-p is too overloaded to carry port meaning: {command}"
            );
        }
    }

    /// The identifier forms that are not ports must still be caught, so the
    /// parse did not replace the check but widened it.
    #[test]
    fn non_port_shared_identifiers_are_still_detected() {
        for command in [
            r#"docker compose --project-name fixed-name up"#,
            r#"COMPOSE_PROJECT_NAME=myapp docker compose up"#,
            r#"DATABASE_URL=postgres://localhost/db npm test"#,
            r#"POSTGRES_DB=app docker compose up"#,
        ] {
            assert!(
                detect(command),
                "a fixed shared name must be flagged: {command}"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_gates;

    struct SilentProgress;

    impl crate::GateProgressSink for SilentProgress {
        fn report(&self, _line: &str) {}
    }

    #[test]
    fn static_diagnostics_are_typed_redacted_and_deterministic() {
        let gates = parse_gates(
            r#"
[[gate]]
name = "service"
command = "SECRET=hidden POSTGRES_PORT=5432 COMPOSE_PROJECT_NAME=app docker compose up | tee result; true"
cost = 3
triggers = ["src/**"]

[[gate]]
name = "service-copy"
command = "SECRET=hidden   POSTGRES_PORT=5432 COMPOSE_PROJECT_NAME=app docker compose up | tee result; true"
cost = 3
triggers = ["src/**"]
"#,
        )
        .unwrap();
        let findings = static_gate_diagnostics(&gates);
        assert_eq!(findings, static_gate_diagnostics(&gates));
        for finding in &findings {
            assert!(!finding.evidence.is_empty());
        }
        let ids = findings
            .iter()
            .map(|finding| finding.id)
            .collect::<Vec<_>>();
        for expected in [
            GateDiagnosticId::MissingTimeout,
            GateDiagnosticId::NoCheapGate,
            GateDiagnosticId::NoFullGate,
            GateDiagnosticId::MissingResourceIsolation,
            GateDiagnosticId::FixedResourceIdentifier,
            GateDiagnosticId::InconsistentFailureClassification,
            GateDiagnosticId::DuplicateGate,
        ] {
            assert!(
                ids.contains(&expected),
                "missing {expected:?}: {findings:#?}"
            );
        }
        let json = serde_json::to_string(&findings).unwrap();
        assert!(!json.contains("SECRET"));
        assert!(!json.contains("hidden"));
    }

    #[test]
    fn safe_worker_and_cache_contracts_avoid_false_shared_resource_findings() {
        let gates = parse_gates(
            r#"
[[gate]]
name = "isolated"
command = "COMPOSE_PROJECT_NAME=$AETHYME_GATE_WORKER_ID docker compose up"
timeout_seconds = 60

[gate.managed_cache]
key = "build"
max_bytes = 1024

[[gate.resources]]
key = "database_port"
kind = "tcp_port"
start = 55000
end = 55999
"#,
        )
        .unwrap();
        let findings = static_gate_diagnostics(&gates);
        assert!(!findings.iter().any(|finding| matches!(
            finding.id,
            GateDiagnosticId::MissingTimeout
                | GateDiagnosticId::MissingResourceIsolation
                | GateDiagnosticId::FixedResourceIdentifier
                | GateDiagnosticId::SharedWritableCache
        )));
    }

    #[test]
    fn exact_head_coverage_finds_stale_broad_and_uncovered_triggers() {
        let tmp = tempfile::tempdir().unwrap();
        std::process::Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(tmp.path())
            .status()
            .unwrap();
        std::fs::create_dir_all(tmp.path().join(".aethyme")).unwrap();
        std::fs::create_dir_all(tmp.path().join("src/api")).unwrap();
        std::fs::create_dir_all(tmp.path().join("web")).unwrap();
        for index in 0..20 {
            std::fs::write(
                tmp.path().join(format!("src/api/module-{index}.rs")),
                "fn source() {}\n",
            )
            .unwrap();
        }
        for (path, contents) in [
            ("web/app.ts", "export const app = 1;\n"),
            ("README.md", "readme\n"),
        ] {
            std::fs::write(tmp.path().join(path), contents).unwrap();
        }
        std::fs::write(
            tmp.path().join(crate::GATES_CONFIG_RELPATH),
            "[[gate]]\nname='broad'\ncommand='true'\ncost=3\ntimeout_seconds=60\ntriggers=['src/**', 'missing/**']\n",
        )
        .unwrap();
        let status = std::process::Command::new("git")
            .args(["add", "-A"])
            .current_dir(tmp.path())
            .status()
            .unwrap();
        assert!(status.success());
        let status = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-qm",
                "fixture",
            ])
            .current_dir(tmp.path())
            .status()
            .unwrap();
        assert!(status.success());

        let report = inspect_gate_quality(&crate::GitRepo::discover(tmp.path()).unwrap()).unwrap();
        assert_eq!(report.source_file_count, 21);
        assert_eq!(report.gates[0].matched_source_paths, 20);
        assert!(
            report
                .findings
                .iter()
                .any(|finding| { finding.id == GateDiagnosticId::TriggerMatchesNoTrackedPath })
        );
        assert!(report.findings.iter().any(|finding| {
            finding.id == GateDiagnosticId::UncoveredSourceArea && finding.summary.contains("web")
        }));
        assert!(
            report
                .findings
                .iter()
                .any(|finding| finding.id == GateDiagnosticId::ExpensiveBroadTrigger)
        );
        assert!(
            !serde_json::to_string(&report)
                .unwrap()
                .contains(tmp.path().to_string_lossy().as_ref())
        );
    }

    #[test]
    fn invalid_timeout_is_advisory_for_doctor_but_invalid_for_execution() {
        let tmp = tempfile::tempdir().unwrap();
        std::process::Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(tmp.path())
            .status()
            .unwrap();
        std::fs::create_dir_all(tmp.path().join(".aethyme")).unwrap();
        std::fs::write(
            tmp.path().join(crate::GATES_CONFIG_RELPATH),
            "[[gate]]\nname='bad'\ncommand='true'\ntimeout_seconds=0\n",
        )
        .unwrap();
        let status = std::process::Command::new("git")
            .args(["add", "-A"])
            .current_dir(tmp.path())
            .status()
            .unwrap();
        assert!(status.success());
        let status = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-qm",
                "fixture",
            ])
            .current_dir(tmp.path())
            .status()
            .unwrap();
        assert!(status.success());
        let repo = crate::GitRepo::discover(tmp.path()).unwrap();
        let report = inspect_gate_quality(&repo).unwrap();
        assert!(
            report
                .findings
                .iter()
                .any(|finding| finding.id == GateDiagnosticId::InvalidTimeout)
        );
        assert!(matches!(
            crate::load_gates(tmp.path()),
            Err(crate::GateConfigError::BadTimeout { .. })
        ));
    }

    /// #170: the fallback key is now correct, but it is still not the
    /// cross-clone identity a declared pool reads as -- and it rotates if
    /// the checkout moves. Raised only for a gate that stakes something on
    /// it, so a repository with no pools and no caches stays quiet.
    #[test]
    fn an_originless_key_is_reported_only_for_gates_that_stake_something_on_it() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join(".aethyme")).unwrap();
        std::fs::write(
            tmp.path().join(crate::GATES_CONFIG_RELPATH),
            concat!(
                "[[gate]]\nname='plain'\ncommand='true'\ntimeout_seconds=30\n\n",
                "[[gate]]\nname='pooled'\ncommand='true'\ntimeout_seconds=30\nresource_ttl_seconds=30\n",
                "[[gate.resources]]\nkey='slot'\nkind='exclusive_key'\nname='aethyme-unit-170'\n",
            ),
        )
        .unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["add", "-A"],
            vec![
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-qm",
                "fixture",
            ],
        ] {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(tmp.path())
                .status()
                .unwrap();
            assert!(status.success());
        }

        let repo = crate::GitRepo::discover(tmp.path()).unwrap();
        let flagged = |report: &GateDoctorReport| {
            report
                .findings
                .iter()
                .filter(|f| f.id == GateDiagnosticId::OriginlessCoordinationKey)
                .map(|f| f.gate.clone().unwrap())
                .collect::<Vec<_>>()
        };

        // No origin: only the gate with something to lose is named.
        assert_eq!(flagged(&inspect_gate_quality(&repo).unwrap()), ["pooled"]);

        // With an origin the key is the remote's, and the notice goes away.
        let status = std::process::Command::new("git")
            .args([
                "remote",
                "add",
                "origin",
                "https://example.invalid/org/app.git",
            ])
            .current_dir(tmp.path())
            .status()
            .unwrap();
        assert!(status.success());
        assert!(flagged(&inspect_gate_quality(&repo).unwrap()).is_empty());
    }

    #[test]
    fn probe_is_disposable_detects_all_mutation_classes_and_skips_normal_cache() {
        let tmp = tempfile::tempdir().unwrap();
        std::process::Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(tmp.path())
            .status()
            .unwrap();
        std::fs::create_dir_all(tmp.path().join(".aethyme")).unwrap();
        std::fs::write(
            tmp.path().join(".gitignore"),
            "ignored.txt\n.aethyme/broker.db*\n.aethyme/logs/\n.aethyme/run/\n",
        )
        .unwrap();
        std::fs::write(tmp.path().join("tracked.txt"), "before\n").unwrap();
        std::fs::write(
            tmp.path().join(crate::GATES_CONFIG_RELPATH),
            "[[gate]]\nname='mutator'\ncommand='printf after > tracked.txt; touch untracked.txt ignored.txt'\ntimeout_seconds=30\nresource_ttl_seconds=30\n\n[[gate.resources]]\nkey='probe_slot'\nkind='exclusive_key'\nname='aethyme-gate-doctor-unit-probe'\n",
        )
        .unwrap();
        for args in [
            vec!["add", "-A"],
            vec![
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-qm",
                "fixture",
            ],
        ] {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(tmp.path())
                .status()
                .unwrap();
            assert!(status.success());
        }
        let repo = crate::GitRepo::discover(tmp.path()).unwrap();
        let report = probe_gate_quality(&repo, None, &SilentProgress).unwrap();
        let probe = report.probe.unwrap();
        assert!(probe.passed);
        assert!(probe.outcomes[0].acquired_declared_resources);
        assert!(probe.worktree.clean_before);
        assert_eq!(probe.worktree.result_cache, "ephemeral_probe_only");
        assert_eq!(probe.mutations.tracked, ["tracked.txt"]);
        assert_eq!(probe.mutations.untracked, ["untracked.txt"]);
        assert_eq!(probe.mutations.ignored, ["ignored.txt"]);
        assert!(repo.worktree_paths().unwrap().is_empty());
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("tracked.txt")).unwrap(),
            "before\n"
        );

        let tree = repo.working_tree_hash().unwrap();
        let store = crate::BrokerStore::open_in_repo(tmp.path()).unwrap();
        assert!(
            store
                .cached_gate_result("mutator", &tree)
                .unwrap()
                .is_none()
        );
    }

    /// A placement standing in for one the environment produced.
    fn placement(
        directory: &str,
        inside_repository: bool,
        preferred: Option<&str>,
        refusals: &[&str],
    ) -> crate::verification::SlotPlacement {
        crate::verification::SlotPlacement {
            directory: directory.into(),
            inside_repository,
            preferred: preferred.map(Into::into),
            refusals: refusals.iter().map(|refusal| (*refusal).into()).collect(),
            blocking_refusal: None,
        }
    }

    #[test]
    fn a_slot_outside_the_repository_is_not_reported() {
        assert!(
            nested_verification_slot_finding(&placement(
                "/host/run/repo-abc/merge-sim",
                false,
                None,
                &[],
            ))
            .is_none()
        );
    }

    #[test]
    fn a_slot_inside_the_repository_names_the_hazard_and_what_was_refused() {
        let found = nested_verification_slot_finding(&placement(
            "/repo/.aethyme/run/merge-sim",
            true,
            Some("/host/run/repo-abc/merge-sim"),
            &["/host/run/repo-abc/merge-sim: Operation not permitted (os error 1)"],
        ))
        .expect("a nested slot is reported");
        assert_eq!(found.id, GateDiagnosticId::NestedVerificationSlot);
        assert_eq!(found.severity, GateDiagnosticSeverity::Warning);
        assert_eq!(
            found.summary,
            "verification slot is nested inside the repository"
        );
        let evidence = found.evidence.join("\n");
        assert!(
            evidence.contains("placed  /repo/.aethyme/run/merge-sim (fallback)"),
            "{evidence}"
        );
        assert!(
            evidence.contains("wanted  /host/run/repo-abc/merge-sim"),
            "{evidence}"
        );
        assert!(
            evidence.contains("because /host/run/repo-abc/merge-sim: Operation not permitted"),
            "{evidence}"
        );
        // The hazard is the point of the finding: without it a reader sees an
        // unusual path and no reason to care about it.
        assert!(
            found
                .evidence
                .iter()
                .any(|line| line.starts_with("risk") && line.contains("enclosing checkout")),
            "{evidence}"
        );
        assert!(found.remediation.contains("AETHYME_HOST_STATE_DIR"));
    }

    #[test]
    fn an_unavailable_explicit_slot_root_is_reported_without_fallback() {
        let mut placement = placement(
            "/Volumes/External/run/merge-sim",
            false,
            Some("/Volumes/External/run/merge-sim"),
            &["volume /Volumes/External is not mounted"],
        );
        placement.blocking_refusal = Some("volume /Volumes/External is not mounted".into());

        let found = nested_verification_slot_finding(&placement)
            .expect("the blocked explicit root is reported");

        assert_eq!(found.id, GateDiagnosticId::VerificationSlotUnavailable);
        assert_eq!(found.severity, GateDiagnosticSeverity::Warning);
        assert!(found.evidence[0].contains("/Volumes/External/run/merge-sim"));
        assert!(found.evidence[0].contains("is not mounted"));
    }
}
