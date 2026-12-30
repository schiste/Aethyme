//! Status advice for a PR-watch service whose program is gone.

use super::*;

impl Broker {
    /// A warning when this repository's installed PR-watch service names a
    /// program that no longer exists. launchd still reports such a service as
    /// loaded and each pass exits 0, so nothing else says that PR watches and
    /// their deliveries have stopped.
    pub(crate) fn pr_watch_service_status_advice(&self) -> Option<StatusAdvice> {
        let _span = crate::phase_telemetry::span("status_pr_watch_service");
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
        #[cfg(target_os = "macos")]
        {
            let home = std::env::var_os("HOME").map(std::path::PathBuf::from)?;
            let common = match &self.storage_context.git_common_dir {
                Some(common) => common.clone(),
                None => self.main_git_common_dir().ok()?,
            };
            let uuid = crate::store::repository_identity::read_repository_uuid_marker(&common)
                .ok()
                .flatten()?;
            missing_program_advice(&home, &uuid)
        }
    }
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn missing_program_advice(home: &std::path::Path, uuid: &str) -> Option<StatusAdvice> {
    let program = crate::pr_watch_service_install::missing_program(home, uuid)?;
    Some(StatusAdvice {
        id: "pr-watch.service-program-missing",
        severity: StatusAdviceSeverity::Warning,
        reason: "the installed PR-watch service names a program that no longer exists; every pass stops at once while launchd reports the service as loaded",
        summary: "PR watches are not running for this repository: the next Aethyme update repairs the service, or reinstall it as docs/guides/pr-watch-service.md describes".into(),
        session_id: None,
        queue_entry_id: None,
        evidence: vec![format!("missing program: {}", program.display())],
        commands: vec!["aethyme broker advanced watch pr service status --json".into()],
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::missing_program_advice;

    #[test]
    fn advises_only_while_the_program_is_missing() {
        let (_temp, plan) = crate::pr_watch_service_install::tests::fixture();
        let advice = || missing_program_advice(&plan.home, &plan.repository_uuid);
        assert!(advice().is_none(), "no service is installed");
        crate::pr_watch_service_install::install(&plan, &plan.digest).unwrap();
        assert!(advice().is_none(), "the program exists");
        std::fs::remove_file(&plan.broker).unwrap();
        let advice = advice().expect("a missing program is reported");
        assert_eq!(advice.id, "pr-watch.service-program-missing");
        assert!(advice.evidence[0].contains(&*plan.broker.to_string_lossy()));
    }
}
