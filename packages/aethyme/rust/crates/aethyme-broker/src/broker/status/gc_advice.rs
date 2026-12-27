//! Advice on the garbage collection service.

use super::*;

impl Broker {
    /// Whether the scheduled GC sweep service is installed and finished a
    /// pass within two of its intervals (files only, no launchctl). False
    /// off macOS, where there is no service.
    pub(crate) fn gc_sweep_service_sweeping_recently(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else {
                return false;
            };
            let common = match &self.storage_context.git_common_dir {
                Some(common) => common.clone(),
                None => match self.main_git_common_dir() {
                    Ok(common) => common,
                    Err(_) => return false,
                },
            };
            let Ok(Some(uuid)) =
                crate::store::repository_identity::read_repository_uuid_marker(&common)
            else {
                return false;
            };
            // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
            let uid = unsafe { libc::geteuid() };
            crate::gc_sweep_service::sweeping_within(
                &home,
                &uuid,
                uid,
                crate::gc_sweep_service::SWEEP_RECENT_WINDOW_MS,
            )
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    /// Warn when this repository's scheduled GC service is silently gone: it
    /// names a runtime that is no longer installed, a refresh left its record
    /// archived, or a load was meant and never confirmed; or, while it runs,
    /// that its passes reclaimed nothing for two hours with reclaimable
    /// storage in view. A few file reads under the user's Library; no
    /// launchctl. A binding that is gone or no longer current also starts one
    /// detached `gc service status`, whose automatic refresh asks launchd.
    ///
    /// Every form of `broker status` runs this (full, compact, summary and the
    /// session view); `may_repair` is false only for a read-only snapshot
    /// that is not merely routine (a compatibility read-only open). Each
    /// call counts exactly one `gc_service_status_*` or `gc_service_refresh_*`
    /// outcome, so a metrics line always says which branch ran. Off macOS
    /// there is no service and nothing is read or counted.
    ///
    /// `outcome_evidence` adds what this call did about a stale binding
    /// (started, backing off, contended) to the advice evidence. That line
    /// changes from call to call, so the session view, whose sections are
    /// hashed into `--since-revision` tokens, passes false.
    ///
    /// The repository identity is read from the Git common directory the
    /// open already bound (no `git rev-parse` here) and the UUID marker file.
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    pub(crate) fn gc_service_status_advice(
        &self,
        outcome_evidence: bool,
        may_repair: bool,
    ) -> Option<StatusAdvice> {
        // On every platform: the span and the mode say that this form ran
        // the check, so a status form that skips it shows on Linux too.
        let _span = crate::phase_telemetry::span("status_gc_service_runtime");
        crate::phase_telemetry::add(
            if may_repair {
                "status_gc_service_check_may_repair"
            } else {
                "status_gc_service_check_read_only"
            },
            std::time::Duration::ZERO,
        );
        #[cfg(target_os = "macos")]
        {
            let identity = std::env::var_os("HOME")
                .map(std::path::PathBuf::from)
                .and_then(|home| {
                    let common = match &self.storage_context.git_common_dir {
                        Some(common) => common.clone(),
                        None => self.main_git_common_dir().ok()?,
                    };
                    let uuid =
                        crate::store::repository_identity::read_repository_uuid_marker(&common)
                            .ok()
                            .flatten()?;
                    Some((home, uuid))
                });
            let Some((home, uuid)) = identity else {
                crate::gc_sweep_service::ServiceCheck::IdentityUnavailable.count();
                return None;
            };
            // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
            let uid = unsafe { libc::geteuid() };
            let advice = crate::gc_sweep_service::status_service_advice(
                &home,
                &uuid,
                uid,
                &self.main_root_path(),
                outcome_evidence,
                may_repair,
            )?;
            Some(StatusAdvice {
                id: advice.id,
                severity: StatusAdviceSeverity::Warning,
                reason: advice.reason,
                summary: advice.summary.into(),
                session_id: None,
                queue_entry_id: None,
                evidence: advice.evidence,
                commands: advice.commands,
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }
}
