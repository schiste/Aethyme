//! Swapping the revision in place.

use super::{Redeploy, SwapGuard, io, is_transient};
use crate::environments::compile::{CompiledEnvironment, EnvironmentOwner};
use crate::environments::lifecycle::{Lifecycle, LifecycleError, UpOptions};
use crate::environments::spec::HostEnvironmentsFile;
use crate::environments::store::{EnvironmentPhase, StoreError};
use serde_json::json;
use std::io::{self};
use std::path::{Path, PathBuf};
use std::time::Duration;

impl Lifecycle {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn swap_revision(
        &mut self,
        main_root: &Path,
        repository: &str,
        name: &str,
        host: &HostEnvironmentsFile,
        wait: Duration,
        env_id: &str,
        sha: &str,
        stateful: bool,
    ) -> Result<Redeploy, LifecycleError> {
        // Re-read under the lease: another redeployer may have finished.
        let current = self
            .store
            .get(env_id)?
            .ok_or_else(|| StoreError::NotFound(env_id.to_string()))?;
        if current.snapshot.source.commit.as_deref() == Some(sha) {
            return Ok(Redeploy::Unchanged {
                commit: sha.to_string(),
            });
        }
        let current_owner = match &current.owner {
            EnvironmentOwner::Ref { name } => name.clone(),
            EnvironmentOwner::Worktree { .. } => return Err(io("not a shared environment")),
        };
        let (snapshot, export) =
            self.shared_snapshot(main_root, repository, name, sha, host, &current_owner)?;
        let previous_snapshot = current.snapshot.clone();
        let previous_export = current.worktree_root.clone().map(PathBuf::from);
        let from = previous_snapshot.source.commit.clone();
        let names = |s: &CompiledEnvironment| -> Vec<(String, String)> {
            s.components
                .iter()
                .map(|c| (c.name.clone(), format!("{:?}", c.runtime)))
                .collect()
        };
        // Build the new revision in its own export while the old one serves.
        // A failure to run or clean up the build (not the build failing) is
        // retried once (#1524): a process group that outlived its reaping or
        // a transient I/O error says nothing about the revision.
        let built = match self.build_export(&current, &snapshot, &export) {
            Err(error) if is_transient(&error) => {
                self.store.note(
                    env_id,
                    "redeploy build retried",
                    &self.actor,
                    Some(&json!({ "commit": sha, "message": error.to_string() })),
                )?;
                self.build_export(&current, &snapshot, &export)
            }
            other => other,
        };
        if let Err(error) = built {
            let message = error.to_string();
            let detail = super::super::logs::with_log(
                json!({ "code": "redeploy_failed", "failed_commit": sha, "serving": from, "message": message }),
                error.log_run(),
            );
            self.store.set_error(env_id, Some(&detail))?;
            self.store
                .note(env_id, "redeploy build failed", &self.actor, Some(&detail))?;
            return Ok(Redeploy::RolledBack {
                failed: sha.to_string(),
                serving: from,
                error: message,
            });
        }
        // The build can take minutes, and a wake-on-request may have changed
        // the phase meanwhile: decide from the record as it is now (#1524).
        let current = self
            .store
            .get(env_id)?
            .ok_or_else(|| StoreError::NotFound(env_id.to_string()))?;
        // Blue/green when the environment serves: nothing is held. Never for
        // a stateful service: the new slot would start without its data.
        if current.phase == EnvironmentPhase::Active
            && !stateful
            && let Some(outcome) =
                self.blue_green(main_root, repository, name, host, &current, sha)?
        {
            return Ok(outcome);
        }
        if names(&snapshot) != names(&previous_snapshot) {
            // Components added, removed or changed runtime: an in-place swap
            // would never provision them. Recreate at the new revision.
            self.down(env_id, None)?;
            self.up(
                &snapshot,
                &export,
                Some(main_root),
                None,
                &UpOptions {
                    wait,
                    reconfigure: false,
                    recreate: Vec::new(),
                },
            )?;
            self.note_redeployed(
                env_id,
                &current,
                json!({ "from": from, "to": sha, "recreated": "component set changed" }),
            )?;
            return Ok(Redeploy::Redeployed {
                from,
                to: sha.to_string(),
            });
        }
        let _swap = SwapGuard::begin(&self.root, env_id)?;
        // The marker stops new wakes; one already under way finishes first,
        // so the swap waits for it instead of losing the race (#1524).
        let was_active = self.swap_in(env_id, &snapshot, &export)?;
        if !was_active {
            // Parked: swap only; the new revision starts on its next wake.
            self.note_redeployed(
                env_id,
                &current,
                json!({ "from": from, "to": sha, "while": "parked" }),
            )?;
            return Ok(Redeploy::Redeployed {
                from,
                to: sha.to_string(),
            });
        }
        match self.wake(env_id, wait) {
            Ok(_) => {
                self.note_redeployed(env_id, &current, json!({ "from": from, "to": sha }))?;
                Ok(Redeploy::Redeployed {
                    from,
                    to: sha.to_string(),
                })
            }
            Err(error) => {
                // Roll back to the revision that was serving, and say so only
                // if it really serves again.
                let mut message = error.to_string();
                let mut serving = None;
                if let Some(old) = &previous_export {
                    let restored = self
                        .store
                        .replace_snapshot(env_id, &previous_snapshot, old)
                        .map_err(LifecycleError::from)
                        .and_then(|_| self.wake(env_id, wait).map(|_| ()));
                    match restored {
                        Ok(()) => serving = from.clone(),
                        Err(restart) => {
                            message = format!(
                                "{message}; restarting the previous revision failed: {restart}"
                            );
                        }
                    }
                }
                let detail = super::super::logs::with_log(
                    json!({ "code": "redeploy_failed", "failed_commit": sha, "serving": serving, "message": message }),
                    error.log_run(),
                );
                self.store.set_error(env_id, Some(&detail))?;
                self.store
                    .note(env_id, "redeploy rolled back", &self.actor, Some(&detail))?;
                // The failed export is removed by the sweep that follows every
                // redeploy, unless the record still runs from it.
                Ok(Redeploy::RolledBack {
                    failed: sha.to_string(),
                    serving,
                    error: message,
                })
            }
        }
    }
}
