//! Redeploying a shared environment.

use super::{
    DEFAULT_MIN_REDEPLOY_INTERVAL, INPUTS_REVISION_FILE, Redeploy, default_branch_file,
    inputs_digest, io, resolve_ref, shared_operation_key,
};
use crate::environments::lifecycle::{Lifecycle, LifecycleError, now_ms};
use crate::environments::spec::{HostEnvironmentsFile, RedeployOn};
use serde_json::json;
use std::path::Path;
use std::time::Duration;

impl Lifecycle {
    /// Bring the shared environment to its ref's current commit by
    /// hold-and-swap. Debounced by `min_redeploy_interval_seconds` unless
    /// `force`.
    pub fn shared_redeploy(
        &mut self,
        main_root: &Path,
        repository: &str,
        name: &str,
        host: &HostEnvironmentsFile,
        wait: Duration,
        force: bool,
    ) -> Result<Redeploy, LifecycleError> {
        let key = shared_operation_key(repository, name);
        match self.exclusive(repository, &key, Duration::from_secs(5), |this| {
            let result =
                this.shared_redeploy_locked(main_root, repository, name, host, wait, force);
            // Whatever the outcome, only the exports a live slot runs from
            // stay on disk (#1524): failed revisions, superseded ones and any
            // an earlier removal could not finish.
            this.sweep_exports(repository, name);
            result
        }) {
            Some(result) => result,
            None => Ok(Redeploy::InProgress),
        }
    }

    fn shared_redeploy_locked(
        &mut self,
        main_root: &Path,
        repository: &str,
        name: &str,
        host: &HostEnvironmentsFile,
        wait: Duration,
        force: bool,
    ) -> Result<Redeploy, LifecycleError> {
        let file = default_branch_file(main_root)
            .ok_or_else(|| io("the default branch has no environments file"))?;
        let spec = Self::shared_spec(&file, name)?;
        let stateful = spec.stateful;
        let sha = resolve_ref(main_root, &spec.reference).map_err(io)?;
        let env_id = self.serving_env_id(repository, &spec);
        let Some(current) = self.store.get(&env_id)? else {
            self.shared_up_locked(main_root, repository, name, host, wait)?;
            return Ok(Redeploy::Redeployed {
                from: None,
                to: sha,
            });
        };
        // Both checks before exporting, so skipped revisions leave nothing
        // on disk.
        if current.snapshot.source.commit.as_deref() == Some(sha.as_str()) {
            return Ok(Redeploy::Unchanged { commit: sha });
        }
        // Inputs unchanged: record the revision, restart nothing (#1297).
        if spec.redeploy_on == RedeployOn::Inputs
            && let Some(serving) = current.snapshot.source.commit.as_deref()
            && inputs_digest(main_root, serving, &spec.inputs).map_err(io)?
                == inputs_digest(main_root, &sha, &spec.inputs).map_err(io)?
        {
            let recorded = super::super::logs::environment_directory(&self.root, &env_id)
                .map(|d| d.join(INPUTS_REVISION_FILE));
            if recorded
                .as_ref()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .as_deref()
                != Some(sha.as_str())
            {
                if let Some(path) = &recorded {
                    crate::warn_unrecorded(
                        "record the shared revision",
                        std::fs::write(path, &sha),
                    );
                }
                self.store.note(
                    &env_id,
                    "revision recorded",
                    &self.actor,
                    Some(&json!({ "serving": serving, "revision": sha, "reason": "inputs unchanged" })),
                )?;
            }
            return Ok(Redeploy::Unchanged { commit: sha });
        }
        let interval = spec
            .min_redeploy_interval_seconds
            .map_or(DEFAULT_MIN_REDEPLOY_INTERVAL, Duration::from_secs)
            .as_millis() as i64;
        let last = self
            .store
            .transitions(&current.env_id, 200)?
            .iter()
            .rev()
            .find(|t| {
                t.reason == "redeployed"
                    || t.reason == "redeploy rolled back"
                    || t.reason == "redeploy build failed"
            })
            .map(|t| t.at);
        if !force
            && let Some(last) = last
            && now_ms() - last < interval
        {
            return Ok(Redeploy::Deferred {
                until_ms: last + interval,
            });
        }
        self.require_revision_approval(main_root, repository, name, &sha, host)?;
        self.swap_revision(
            main_root, repository, name, host, wait, &env_id, &sha, stateful,
        )
    }
}
