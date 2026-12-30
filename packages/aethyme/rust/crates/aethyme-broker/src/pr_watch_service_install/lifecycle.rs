//! Explicit, exact-namespace launchd control. No provider polling or retries.

use super::*;
use crate::scheduled_service::launchd::Observation;
#[cfg(target_os = "macos")]
use crate::scheduled_service::launchd::launchctl;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

mod checks;
mod control;
mod health;
mod load;

pub(crate) use checks::check_directories;
pub(crate) use checks::checked_file;
use checks::hex;
#[cfg(target_os = "macos")]
pub(crate) use control::control;
#[cfg(test)]
use control::control_with;
use health::health;
pub(super) use load::load;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pr_watch_service_install::tests::fixture;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn installed() -> (tempfile::TempDir, Plan) {
        let (temp, plan) = fixture();
        install(&plan, &plan.digest).unwrap();
        (temp, plan)
    }

    #[test]
    fn exact_confirmation_and_helpers_gate_activation() {
        let (_temp, plan) = installed();
        let mut calls = 0;
        assert!(
            control_with(
                &plan.home,
                &plan.repository_uuid,
                "activate",
                Some("wrong"),
                |_| {
                    calls += 1;
                    Ok(Observation::Success)
                }
            )
            .is_err()
        );
        fs::write(plan.directory.join("aethyme-pr-monitor.py"), "changed").unwrap();
        assert!(
            control_with(
                &plan.home,
                &plan.repository_uuid,
                "activate",
                Some(&plan.digest),
                |_| {
                    calls += 1;
                    Ok(Observation::Success)
                }
            )
            .is_err()
        );
        assert_eq!(calls, 0);
    }

    #[test]
    fn activation_dispatches_only_exact_namespace_once() {
        let (_temp, plan) = installed();
        let mut calls = Vec::new();
        let result = control_with(
            &plan.home,
            &plan.repository_uuid,
            "activate",
            Some(&plan.digest),
            |args| {
                calls.push(args.to_vec());
                Ok(Observation::Success)
            },
        )
        .unwrap();
        assert_eq!(
            calls,
            vec![vec![
                "bootstrap".to_owned(),
                format!("gui/{}", plan.uid),
                plan.unit_path.to_string_lossy().into_owned()
            ]]
        );
        assert_eq!(result["scheduler_state"], "loaded");
        assert_eq!(result["delivery_proven"], false);
    }

    #[test]
    fn retired_runtime_can_be_stopped_without_hashing_or_executing_it() {
        let (_temp, plan) = installed();
        fs::remove_file(&plan.broker).unwrap();
        let mut calls = Vec::new();
        let result = control_with(
            &plan.home,
            &plan.repository_uuid,
            "deactivate",
            Some(&plan.digest),
            |args| {
                calls.push(args.to_vec());
                Ok(Observation::Success)
            },
        )
        .unwrap();
        assert_eq!(
            calls,
            vec![vec![
                "bootout".to_owned(),
                format!("gui/{}/{}", plan.uid, plan.label)
            ]]
        );
        assert_eq!(result["scheduler_state"], "unloaded");
    }

    #[test]
    fn scheduler_errors_are_unknown_and_never_retried() {
        let (_temp, plan) = installed();
        for action in ["status", "activate", "deactivate"] {
            for outcome in [Observation::Refused, Observation::Unknown] {
                let mut count = 0;
                let result = control_with(
                    &plan.home,
                    &plan.repository_uuid,
                    action,
                    Some(&plan.digest),
                    |_| {
                        count += 1;
                        Ok(outcome.clone())
                    },
                )
                .unwrap();
                assert_eq!(count, 1);
                assert_eq!(result["scheduler_state"], "unknown");
                assert_eq!(result["last_pass"]["state"], "unavailable");
            }
        }
    }

    #[test]
    fn forged_names_and_reencoded_manifests_never_reach_launchctl() {
        let (_temp, plan) = installed();
        let manifest = plan.directory.join("plan.json");
        let original = fs::read(&manifest).unwrap();
        let mut forged: Value = serde_json::from_slice(&original).unwrap();
        forged["label"] = json!("other.service");
        // A valid content digest must not authorize a different service target.
        forged["digest"] = json!("");
        let signed = format!("{:x}", Sha256::digest(serde_json::to_vec(&forged).unwrap()));
        forged["digest"] = json!(signed);
        fs::write(&manifest, serde_json::to_vec(&forged).unwrap()).unwrap();
        assert!(
            control_with(
                &plan.home,
                &plan.repository_uuid,
                "deactivate",
                Some(&signed),
                |_| panic!("must refuse forged target")
            )
            .unwrap_err()
            .to_string()
            .contains("namespace")
        );
        fs::write(
            &manifest,
            serde_json::to_vec_pretty(&serde_json::from_slice::<Value>(&original).unwrap())
                .unwrap(),
        )
        .unwrap();
        assert!(
            control_with(
                &plan.home,
                &plan.repository_uuid,
                "status",
                None,
                |_| panic!("must refuse reencoding")
            )
            .is_err()
        );
    }

    #[test]
    fn lock_contention_and_linked_helpers_do_not_dispatch() {
        let (_temp, plan) = installed();
        let claim = claim_installer(&plan.directory, plan.uid).unwrap();
        assert!(
            control_with(
                &plan.home,
                &plan.repository_uuid,
                "deactivate",
                Some(&plan.digest),
                |_| panic!("must refuse busy installer")
            )
            .is_err()
        );
        drop(claim);
        let monitor = plan.directory.join("aethyme-pr-monitor.py");
        fs::remove_file(&monitor).unwrap();
        symlink(&plan.broker, &monitor).unwrap();
        assert!(
            control_with(
                &plan.home,
                &plan.repository_uuid,
                "activate",
                Some(&plan.digest),
                |_| panic!("must refuse symlink")
            )
            .is_err()
        );
    }

    #[test]
    fn health_requires_generation_identity_and_fresh_clock_without_claiming_delivery() {
        let (_temp, plan) = installed();
        let path = plan.directory.join("health.json");
        let generation = "a".repeat(64);
        let mut value = json!({"schema":"aethyme.pr-monitor-health/v1","generation":generation,"identity":"verified","finished_unix_ms":1000000,"delivery":"attempted","tick":"completed","outbox":"empty"});
        let write = |v: &Value| {
            fs::write(&path, serde_json::to_vec(v).unwrap()).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        };
        write(&value);
        let report = health(&plan.directory, plan.uid, Some(&generation), 300, 1000001);
        assert_eq!(report["state"], "bound_recent");
        assert_eq!(report["delivery_proven"], false);
        assert_eq!(
            health(&plan.directory, plan.uid, Some(&generation), 300, 2000000)["state"],
            "bound_stale_or_clock_unknown"
        );
        assert_eq!(
            health(&plan.directory, plan.uid, Some(&generation), 300, 999999)["state"],
            "bound_stale_or_clock_unknown"
        );
        value["identity"] = json!("failed");
        write(&value);
        assert_eq!(
            health(&plan.directory, plan.uid, Some(&generation), 300, 1000001)["state"],
            "unbound"
        );
        assert_eq!(
            health(&plan.directory, plan.uid, None, 300, 1000001)["state"],
            "unbound"
        );
    }
}
