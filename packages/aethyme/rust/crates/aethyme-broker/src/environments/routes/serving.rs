//! Which record serves a shared environment.

use super::SharedRouteGroup;
use crate::environments::compile::EnvironmentOwner;
use crate::environments::store::{EnvironmentRecord, EnvironmentStore, StoreError};
use std::collections::{BTreeMap, BTreeSet};

impl SharedRouteGroup {
    pub(super) fn default_owner(&self) -> Result<&str, StoreError> {
        let mut owners = self.owners.iter().map(String::as_str);
        match (owners.next(), owners.next()) {
            (Some(owner), None) => Ok(owner),
            _ => Err(StoreError::Corrupt(format!(
                "shared environment {:?} has no unique owner for an absent serving pointer",
                self.shared_name
            ))),
        }
    }
}

pub(super) fn shared_route_groups(
    records: &[EnvironmentRecord],
) -> Result<BTreeMap<(String, String), SharedRouteGroup>, StoreError> {
    let mut groups: BTreeMap<(String, String), SharedRouteGroup> = BTreeMap::new();
    for record in records
        .iter()
        .filter(|record| record.phase.retains_worktree())
    {
        let EnvironmentOwner::Ref { name } = &record.owner else {
            continue;
        };
        let Some((shared_name, reference)) = name.split_once('@') else {
            return Err(StoreError::Corrupt(format!(
                "shared environment owner {name:?} has no reference separator"
            )));
        };
        if shared_name.is_empty() || reference.is_empty() {
            return Err(StoreError::Corrupt(format!(
                "shared environment owner {name:?} is incomplete"
            )));
        }
        let key = (record.repository.clone(), shared_name.to_string());
        groups
            .entry(key)
            .or_insert_with(|| SharedRouteGroup {
                repository: record.repository.clone(),
                shared_name: shared_name.to_string(),
                owners: BTreeSet::new(),
            })
            .owners
            .insert(name.clone());
    }
    Ok(groups)
}

pub(super) fn current_serving_record(
    store: &EnvironmentStore,
    records: &[EnvironmentRecord],
    group: &SharedRouteGroup,
    owner: &str,
    pointer_exists: bool,
) -> Result<Option<EnvironmentRecord>, StoreError> {
    let mut matches: Vec<String> = records
        .iter()
        .filter(|record| {
            record.repository == group.repository
                && record.phase.retains_worktree()
                && matches!(&record.owner, EnvironmentOwner::Ref { name } if name == owner)
        })
        .map(|record| record.env_id.clone())
        .collect();
    let missing_pointer_fallback = !pointer_exists
        && group
            .default_owner()
            .is_ok_and(|default_owner| default_owner == owner);
    if matches.len() != 1 && !(matches.is_empty() && missing_pointer_fallback) {
        matches = store
            .list(Some(&group.repository))?
            .into_iter()
            .filter(|record| {
                record.phase.retains_worktree()
                    && matches!(&record.owner, EnvironmentOwner::Ref { name } if name == owner)
            })
            .map(|record| record.env_id)
            .collect();
    }
    let env_id = match matches.as_slice() {
        [env_id] => env_id,
        [] if missing_pointer_fallback => return Ok(None),
        [] => {
            return Err(StoreError::Corrupt(format!(
                "serving pointer for shared environment {:?} names {owner:?}, but no live record exists",
                group.shared_name
            )));
        }
        _ => {
            return Err(StoreError::Corrupt(format!(
                "serving pointer for shared environment {:?} names {owner:?}, but multiple live records match",
                group.shared_name
            )));
        }
    };
    let Some(record) = store.get(env_id)? else {
        return Err(StoreError::NotFound(env_id.clone()));
    };
    if record.repository != group.repository
        || !matches!(&record.owner, EnvironmentOwner::Ref { name } if name == owner)
        || !record.phase.retains_worktree()
    {
        return Err(StoreError::Corrupt(format!(
            "serving record {env_id} changed while its route snapshot was built"
        )));
    }
    Ok(Some(record))
}
