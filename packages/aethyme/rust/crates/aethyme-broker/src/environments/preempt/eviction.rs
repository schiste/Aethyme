//! Preempting one environment and recording it.

use super::PREEMPTED_EVENT;
use crate::environments::activity::has_live_busy_marker;
use crate::environments::compile::CompiledEnvironment;
use crate::environments::lifecycle::Lifecycle;
use crate::environments::store::{EnvironmentPhase, EnvironmentRecord};
use serde_json::json;
use std::collections::BTreeSet;
use std::path::Path;

impl Lifecycle {
    /// Append an [`PREEMPTED_EVENT`] to the broker events of every repository
    /// involved (each victim's and the beneficiary's, once each), so a
    /// victim's owning session learns from its own repository that it was
    /// preempted and by whom. Best effort: the environments store already
    /// holds the authoritative notes, so a repository whose broker database is
    /// missing, or at another schema, is skipped with a warning rather than
    /// failing a preemption that has already happened.
    pub(super) fn mirror_preemption(
        &self,
        requester: &CompiledEnvironment,
        pool: &str,
        shortfall: u32,
        victims: &[EnvironmentRecord],
    ) {
        let beneficiary_root = self
            .store
            .get(&requester.env_id)
            .ok()
            .flatten()
            .and_then(|record| record.main_root);
        let mut roots: BTreeSet<String> =
            victims.iter().filter_map(|v| v.main_root.clone()).collect();
        roots.extend(beneficiary_root);
        let payload = json!({
            "beneficiary": requester.env_id,
            "beneficiary_repository": requester.repository,
            "victims": victims
                .iter()
                .map(|v| json!({ "env_id": v.env_id, "repository": v.repository, "units": v.snapshot.units }))
                .collect::<Vec<_>>(),
            "pool": pool,
            "shortfall_units": shortfall,
        })
        .to_string();
        for root in roots {
            let recorded =
                crate::BrokerStore::open_current_in_repo(Path::new(&root)).and_then(|store| {
                    match store {
                        Some(mut store) => store
                            .append_event(PREEMPTED_EVENT, None, Some(&payload))
                            .map(drop),
                        None => Ok(()),
                    }
                });
            crate::warn_unrecorded(
                &format!("record the preemption in {root}'s broker events"),
                recorded,
            );
        }
    }

    /// Park one victim under its own operation lock, re-checking there that
    /// it is still active, unpinned and not busy. True only when this call
    /// moved it to parked; a victim another operation holds, or whose stop
    /// could not be proven (it is quarantined with its capacity), is skipped.
    pub(super) fn preempt_one(&mut self, env_id: &str, beneficiary: &str, now: i64) -> bool {
        let Ok(_operation) = self.operation_lock(env_id) else {
            return false;
        };
        let Ok(Some(record)) = self.store.get(env_id) else {
            return false;
        };
        if record.phase != EnvironmentPhase::Active
            || record.pinned_until.is_some_and(|until| until > now)
            || has_live_busy_marker(&self.root, env_id)
        {
            return false;
        }
        let actor = std::mem::replace(&mut self.actor, beneficiary.to_string());
        let result = self.park_locked(env_id, "preempted");
        self.actor = actor;
        match result {
            Ok(_) => true,
            Err(error) => {
                crate::warn_unrecorded(&format!("preempt {env_id}"), Err::<(), _>(error));
                false
            }
        }
    }
}
