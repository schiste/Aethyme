//! Keeping shared environments current.

use super::{
    Redeploy, automatic_retry_after, declared_file, declared_spec_for_owner, home, is_export_name,
    remove_tree, resolve_ref, shared_operation_key,
};
use crate::environments::ENVIRONMENTS_FILE;
use crate::environments::compile::EnvironmentOwner;
use crate::environments::lifecycle::{Lifecycle, LifecycleError, now_ms};
use crate::environments::spec::{HostEnvironmentsFile, SharedSpec};
use std::path::{Path, PathBuf};
use std::time::Duration;

impl Lifecycle {
    /// Remove every export of shared environment `name` that no live slot
    /// runs from (#1524). Called under the shared operation key after every
    /// up, redeploy and destroy, so it also reclaims exports an earlier
    /// removal could not finish. Only directories named like an export (or
    /// its staging directory) are touched, and nothing at all when the store
    /// cannot say which exports are in use.
    pub(in crate::environments) fn sweep_exports(
        &self,
        repository: &str,
        name: &str,
    ) -> Vec<PathBuf> {
        let directory = home(&self.root, repository, name);
        let Ok(entries) = std::fs::read_dir(&directory) else {
            return Vec::new();
        };
        let records = match self.store.list(Some(repository)) {
            Ok(records) => records,
            Err(error) => {
                crate::warn_unrecorded(
                    "list shared environments to sweep exports",
                    Err::<(), _>(error),
                );
                return Vec::new();
            }
        };
        let in_use: Vec<PathBuf> = records
            .into_iter()
            .filter(|record| record.phase.retains_worktree())
            .filter(|record| {
                matches!(&record.owner, EnvironmentOwner::Ref { name: owner }
                    if owner.split('@').next() == Some(name))
            })
            .filter_map(|record| record.worktree_root.map(PathBuf::from))
            .flat_map(|path| {
                let canonical = path.canonicalize().ok();
                std::iter::once(path).chain(canonical)
            })
            .collect();
        let mut removed = Vec::new();
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let file_name = entry.file_name();
            let file_name = file_name.to_string_lossy();
            let stem = file_name.strip_suffix(".staging").unwrap_or(&file_name);
            if !is_export_name(stem) {
                continue;
            }
            let path = entry.path();
            let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
            if in_use
                .iter()
                .any(|used| *used == path || *used == canonical)
            {
                continue;
            }
            match remove_tree(&path) {
                Ok(()) => removed.push(path),
                Err(error) => crate::warn_unrecorded(
                    &format!(
                        "remove the unused shared export {} (retried on the next redeploy)",
                        path.display()
                    ),
                    Err::<(), _>(error),
                ),
            }
        }
        removed
    }

    /// Supervisor work for one repository: redeploy live shared environments
    /// whose ref moved, and destroy those no longer declared on the default
    /// branch. Returns what it did, one line per action.
    pub fn sync_shared(
        &mut self,
        main_root: &Path,
        repository: &str,
        host: &HostEnvironmentsFile,
    ) -> Result<Vec<String>, LifecycleError> {
        let declared: Vec<SharedSpec> = match declared_file(main_root) {
            Ok(file) => file.map(|file| file.shared).unwrap_or_default(),
            // Unreadable is not "nothing declared": destroy nothing.
            Err(error) => {
                return Ok(vec![format!(
                    "skipped: the default branch's {ENVIRONMENTS_FILE} cannot be read ({error}); nothing destroyed or redeployed"
                )]);
            }
        };
        let mut actions = Vec::new();
        for record in self.store.list(Some(repository))? {
            let EnvironmentOwner::Ref { name } = &record.owner else {
                continue;
            };
            if !record.phase.retains_worktree() {
                continue;
            }
            let shared = name.split('@').next().unwrap_or_default().to_string();
            let Some(spec) = declared_spec_for_owner(&declared, name) else {
                let env_id = record.env_id.clone();
                let key = shared_operation_key(repository, &shared);
                match self.exclusive(
                    repository,
                    &key,
                    Duration::ZERO,
                    |this| -> Result<bool, LifecycleError> {
                        let Some(current) = this.store.get(&env_id)? else {
                            return Ok(false);
                        };
                        if !current.phase.retains_worktree() {
                            return Ok(false);
                        }
                        this.down(&env_id, None)?;
                        Ok(true)
                    },
                ) {
                    Some(Ok(true)) => actions.push(format!(
                        "destroyed {shared}: no longer declared on the default branch"
                    )),
                    Some(Ok(false)) => {}
                    Some(Err(error)) => {
                        actions.push(format!("destroying {shared} failed: {error}"));
                    }
                    None => actions.push(format!(
                        "skipped destroying {shared}: a shared operation is in progress"
                    )),
                }
                continue;
            };
            if *name != self.serving_owner(repository, spec) {
                // An idle slot left by an interrupted blue/green redeploy.
                // Recheck the selected slot under the same key as redeploys;
                // the earlier list may now describe the serving slot.
                let key = shared_operation_key(repository, &shared);
                let env_id = record.env_id.clone();
                let owner = name.clone();
                if let Some(true) =
                    self.exclusive(repository, &key, Duration::ZERO, |this| -> bool {
                        if this.serving_owner(repository, spec) == owner {
                            return false;
                        }
                        this.retire_slot(&env_id);
                        true
                    })
                {
                    actions.push(format!("retired an idle {shared} slot ({env_id})"));
                }
                continue;
            }
            if spec.profile != record.profile {
                // Its id is per profile: without this the old one would be
                // kept forever beside the new one.
                let env_id = record.env_id.clone();
                let key = shared_operation_key(repository, &shared);
                match self.exclusive(
                    repository,
                    &key,
                    Duration::ZERO,
                    |this| -> Result<bool, LifecycleError> {
                        let Some(current) = this.store.get(&env_id)? else {
                            return Ok(false);
                        };
                        if !current.phase.retains_worktree() {
                            return Ok(false);
                        }
                        this.down(&env_id, None)?;
                        Ok(true)
                    },
                ) {
                    Some(Ok(true)) => actions.push(format!(
                        "destroyed {shared} ({}): its profile changed to {}",
                        record.profile, spec.profile
                    )),
                    Some(Ok(false)) | None => continue,
                    Some(Err(error)) => {
                        actions.push(format!("replacing {shared} failed: {error}"));
                        continue;
                    }
                }
            }
            // Only the supervisor applies failure backoff. Explicit redeploys
            // retain their existing debounce/--force behaviour. A new commit
            // gets an attempt before previous identical failures count.
            if let Ok(sha) = resolve_ref(main_root, &spec.reference) {
                let history = match self.store.transitions(&record.env_id, 200) {
                    Ok(history) => history,
                    Err(error) => {
                        actions.push(format!(
                            "skipped redeploy of {shared}: cannot read retry history: {error}"
                        ));
                        continue;
                    }
                };
                if automatic_retry_after(&history, &sha).is_some_and(|until| now_ms() < until) {
                    continue;
                }
            }
            // One environment's failure never stops the others.
            match self.shared_redeploy(
                main_root,
                repository,
                &shared,
                host,
                Duration::from_secs(300),
                false,
            ) {
                Ok(Redeploy::Redeployed { to, .. }) => {
                    actions.push(format!("redeployed {shared} to {to}"))
                }
                Ok(Redeploy::RolledBack {
                    failed, serving, ..
                }) => actions.push(match serving {
                    Some(_) => format!(
                        "redeploy of {shared} to {failed} failed; previous revision serves"
                    ),
                    None => format!(
                        "redeploy of {shared} to {failed} failed and the previous revision did not restart"
                    ),
                }),
                Ok(Redeploy::Unchanged { .. } | Redeploy::Deferred { .. } | Redeploy::InProgress) => {}
                Err(LifecycleError::NotApproved(refusal)) => {
                    actions.extend(self.unapproved_once(&record.env_id, &shared, &refusal));
                }
                Err(error) => actions.push(format!("redeploy of {shared} failed: {error}")),
            }
        }
        Ok(actions)
    }
}
