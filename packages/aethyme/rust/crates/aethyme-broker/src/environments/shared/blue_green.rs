//! Redeploying beside the serving slot.

use super::{
    BLUE_GREEN_CAPACITY_WAIT, Redeploy, alias_host, io, other_slot, serving_pointer_snapshot,
};
use crate::environments::compile::EnvironmentOwner;
use crate::environments::lifecycle::{Lifecycle, LifecycleError, UpOptions};
use crate::environments::spec::HostEnvironmentsFile;
use crate::environments::store::EnvironmentRecord;
use serde_json::json;
use std::io::{self};
use std::path::Path;

impl Lifecycle {
    /// Bring the idle slot up at `sha` while `current` serves, then move the
    /// serving pointer and the alias to it and destroy `current`. `None` when
    /// the pool has no room for a second slot (the caller holds and swaps
    /// instead). A slot that fails to come up is destroyed; `current` is
    /// never touched.
    pub(super) fn blue_green(
        &mut self,
        main_root: &Path,
        repository: &str,
        name: &str,
        host: &HostEnvironmentsFile,
        current: &EnvironmentRecord,
        sha: &str,
    ) -> Result<Option<Redeploy>, LifecycleError> {
        let EnvironmentOwner::Ref {
            name: current_owner,
        } = &current.owner
        else {
            return Ok(None);
        };
        let next_owner = other_slot(current_owner);
        // A first blue/green redeploy must make the current serving owner
        // explicit before the second owner's record can appear. Once both
        // slots exist, a missing pointer cannot distinguish a blue/green pair
        // from two valid refs whose names differ by `#b`.
        let pointer = serving_pointer_snapshot(&self.root, repository, name, Some(current_owner))
            .map_err(io)?;
        if pointer.exists() && pointer.owner() != Some(current_owner.as_str()) {
            return Err(io(format!(
                "serving pointer for shared environment {name:?} does not name current owner {current_owner:?}"
            )));
        }
        drop(pointer);
        self.set_serving(repository, name, current_owner)?;

        let (snapshot, export) =
            self.shared_snapshot(main_root, repository, name, sha, host, &next_owner)?;
        // A slot left by an interrupted redeploy.
        self.retire_slot(&snapshot.env_id);
        let from = current.snapshot.source.commit.clone();
        let started = self.up(
            &snapshot,
            &export,
            Some(main_root),
            None,
            &UpOptions {
                wait: BLUE_GREEN_CAPACITY_WAIT,
                reconfigure: false,
                recreate: Vec::new(),
            },
        );
        let next = match started {
            Ok(next) => next,
            Err(error) if error.code() == "capacity_timeout" => {
                self.retire_slot(&snapshot.env_id);
                return Ok(None);
            }
            Err(error) => {
                self.retire_slot(&snapshot.env_id);
                let message = error.to_string();
                let detail = super::super::logs::with_log(
                    json!({ "code": "redeploy_failed", "failed_commit": sha, "serving": from, "message": message, "strategy": "blue_green" }),
                    error.log_run(),
                );
                self.store.set_error(&current.env_id, Some(&detail))?;
                self.store.note(
                    &current.env_id,
                    "redeploy rolled back",
                    &self.actor,
                    Some(&detail),
                )?;
                return Ok(Some(Redeploy::RolledBack {
                    failed: sha.to_string(),
                    serving: from,
                    error: message,
                }));
            }
        };
        // Flip: the alias moves before the pointer, so the new slot answers
        // first; the old slot keeps answering its own hosts until destroyed.
        let alias = alias_host(repository, name, &next.snapshot.route_domain);
        self.set_alias(&next.env_id, Some(&alias))?;
        self.set_serving(repository, name, &next_owner)?;
        self.set_alias(&current.env_id, None)?;
        crate::warn_unrecorded(
            "destroy the previous shared slot",
            self.down(&current.env_id, None),
        );
        self.note_redeployed(
            &next.env_id,
            current,
            json!({ "from": from, "to": sha, "strategy": "blue_green", "previous": current.env_id }),
        )?;
        Ok(Some(Redeploy::Redeployed {
            from,
            to: sha.to_string(),
        }))
    }
}
