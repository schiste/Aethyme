//! The checks `doctor` runs.

use super::*;

impl Broker {
    pub(in super::super) fn doctor_inner(
        &mut self,
        fix_version: bool,
    ) -> Result<DoctorReport, BrokerOpError> {
        let started = std::time::Instant::now();
        let deadline = started + status_inspection_budget();
        let _git_deadline = crate::git::limit_git_until(deadline);
        let mut phase_timings_ms = std::collections::BTreeMap::new();
        let mut budget_cut = Vec::new();
        let mut phase = |name: &str, since: std::time::Instant| {
            let elapsed = phase_timings_ms.entry(name.to_string()).or_insert(0u64);
            *elapsed = elapsed.saturating_add(since.elapsed().as_millis() as u64);
        };
        let integrity = self.store.integrity_check()?;

        let live_sessions = self.store.live_sessions()?;
        let mut missing_worktrees = Vec::new();
        let mut missing_worktrees_cut = false;
        // A parked session's checkout is absent on purpose.
        let parked = self.parked_checkouts();
        for session in &live_sessions {
            if std::time::Instant::now() >= deadline {
                missing_worktrees_cut = true;
                break;
            }
            if matches!(
                session.status,
                SessionStatus::Active | SessionStatus::Idle | SessionStatus::Stale
            ) && !parked.contains_key(&session.id)
                && !Path::new(&session.worktree_path).exists()
            {
                missing_worktrees.push(session.id);
            }
        }
        if missing_worktrees_cut {
            budget_cut.push("missing_worktrees".into());
        }

        let mut orphaned_pidfiles = Vec::new();
        let mut gate_pidfiles_cut = false;
        let run_dir = self.main_root.join(".aethyme/run/gates");
        if let Ok(entries) = std::fs::read_dir(&run_dir) {
            for entry in entries.flatten() {
                if std::time::Instant::now() >= deadline {
                    gate_pidfiles_cut = true;
                    break;
                }
                let Ok(content) = std::fs::read_to_string(entry.path()) else {
                    continue;
                };
                let alive = content
                    .split_whitespace()
                    .next()
                    .and_then(|pid| pid.parse::<i64>().ok())
                    .map(pid_alive)
                    .unwrap_or(false);
                if !alive {
                    let _ = std::fs::remove_file(entry.path());
                    orphaned_pidfiles.push(entry.file_name().to_string_lossy().into_owned());
                }
            }
        }
        if gate_pidfiles_cut {
            budget_cut.push("gate_pidfiles".into());
        }

        let purged_stale_leases = if std::time::Instant::now() < deadline {
            self.store.purge_leases_of_cleaned_sessions()?
        } else {
            budget_cut.push("stale_lease_purge".into());
            0
        };
        phase("store", started);
        // Inspect the selected binary before retention can consume the shared
        // Git deadline. A partial inventory must not starve this cheap check.
        let version_started = std::time::Instant::now();
        let mut version = crate::version::inspect_version(&self.main_root);
        phase("version", version_started);
        let retention_started = std::time::Instant::now();
        let retention = self.gc_health_until(deadline)?;
        budget_cut.extend(retention.deferred_checks.iter().cloned());
        phase("retention", retention_started);
        // Keep explicit repair after read-only inventory, as before. Refresh
        // its source after inventory and include repair in the version timing.
        let version_repair = if fix_version {
            let repair_started = std::time::Instant::now();
            version = crate::version::inspect_version(&self.main_root);
            let repair = self.repair_local_cli_version(&version);
            phase("version", repair_started);
            Some(repair)
        } else {
            None
        };
        // No session moves integration any more: submit never promotes.
        let integration_movement = None;
        let unpushed_started = std::time::Instant::now();
        let unpushed_work = match self.unpushed_work_within(now_ms(), Some(deadline)) {
            Ok(report) => report,
            Err(_) if std::time::Instant::now() >= deadline => {
                budget_cut.push("unpushed_commits".into());
                crate::UnpushedWorkReport {
                    not_inspected_sessions: live_sessions
                        .iter()
                        .map(|session| session.id)
                        .collect(),
                    ..crate::UnpushedWorkReport::default()
                }
            }
            Err(error) => return Err(error),
        };
        if !unpushed_work.not_inspected_sessions.is_empty() {
            budget_cut.push("unpushed_commits".to_string());
        }
        phase("unpushed", unpushed_started);
        let rest_started = std::time::Instant::now();
        let recent_command_failures = if std::time::Instant::now() < deadline {
            let failures = self.recent_command_failures(now_ms())?;
            if std::time::Instant::now() < deadline {
                failures
            } else {
                budget_cut.push("recent_command_failures".into());
                Vec::new()
            }
        } else {
            budget_cut.push("recent_command_failures".into());
            Vec::new()
        };
        let hooks_path = if std::time::Instant::now() < deadline {
            let finding = crate::hooks::inspect_hooks_path(&self.main_root);
            if std::time::Instant::now() < deadline {
                finding
            } else {
                budget_cut.push("hooks_path".into());
                None
            }
        } else {
            budget_cut.push("hooks_path".into());
            None
        };
        let leftover_integration_work = if std::time::Instant::now() < deadline {
            match self.leftover_integration_work() {
                Ok(work) => work,
                Err(_) if std::time::Instant::now() >= deadline => {
                    budget_cut.push("integration_drift".into());
                    None
                }
                Err(error) => return Err(error),
            }
        } else {
            budget_cut.push("integration_drift".into());
            None
        };
        phase("leftover_and_hooks", rest_started);
        let environment_budgets_over = if std::time::Instant::now() < deadline {
            crate::environments::budgets::repository_over_budget(&self.main_root, &self.repo)
        } else {
            budget_cut.push("environment_budgets".into());
            Vec::new()
        };
        // A journal that cannot be read is not a broker fault; `issues
        // upsert` reports it when it next runs.
        let automation_issue_refusals =
            crate::recent_outcome_issue_refusals(&self.main_root).unwrap_or_default();
        let preparation_rotation_recovery = self.preparation_rotation_recoveries();
        phase("total", started);

        Ok(DoctorReport {
            integrity,
            version,
            version_repair,
            missing_worktrees,
            orphaned_pidfiles,
            purged_stale_leases,
            retention,
            integration_movement,
            unpushed_work,
            recent_command_failures,
            hooks_path,
            leftover_integration_work,
            environment_budgets_over,
            automation_issue_refusals,
            preparation_rotation_recovery,
            phase_timings_ms,
            deferred_checks: budget_cut.clone(),
            budget_cut,
        })
    }
}
