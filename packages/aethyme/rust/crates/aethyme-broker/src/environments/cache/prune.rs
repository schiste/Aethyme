//! The bounded cache prune.

use super::{
    PRUNE_INVENTORY_BUDGET, PRUNE_WAIT, PruneReport, TEMPLATE_ID_VARIABLE, TemplateKeep,
    attach_prune_counters, budget_bytes, cache_gc_deadline, entries_in_use_until, repository_dir,
    template_prune_identity,
};
use crate::environments::exec::run_hook_in_directory_fd;
use crate::environments::lifecycle::Lifecycle;
use std::time::Instant;

impl Lifecycle {
    pub(super) fn prune_cache_inner(
        &mut self,
        all: bool,
        keep: Option<TemplateKeep>,
    ) -> PruneReport {
        let mut report = PruneReport::default();
        let inventory_deadline = Some(Instant::now() + PRUNE_INVENTORY_BUDGET);
        let inventory_span = crate::phase_telemetry::span("env_cache_prune_inventory");
        let inventory = crate::resources::cache_gc_fs::inventory_for_prune(
            &self.root,
            inventory_deadline,
            all || keep.is_some(),
        );
        drop(inventory_span);
        let inventory = match inventory {
            Ok(Some(inventory)) => inventory,
            Ok(None) => return report,
            Err(error) => {
                report.refused = Some(error.to_string());
                return report;
            }
        };
        let in_use_span = crate::phase_telemetry::span("env_cache_prune_in_use");
        let in_use = entries_in_use_until(
            &self.store,
            &self.root,
            Some(Instant::now() + PRUNE_INVENTORY_BUDGET),
        );
        drop(in_use_span);
        let in_use = match in_use {
            Ok(entries) => entries,
            Err(reason) => {
                report.refused = Some(reason);
                return report;
            }
        };

        let cache_root = inventory.cache_root.clone();
        let cache_identity = inventory.cache_identity;
        let mut total = inventory.host_total_bytes;
        let mut build_entries = inventory.builds;
        build_entries.sort_by_key(|entry| entry.last_used_at_ms.unwrap_or(0));
        let mut template_entries = inventory.templates;
        template_entries.sort_by(|left, right| left.path.cmp(&right.path));

        let mut valid_templates = Vec::new();
        for entry in template_entries {
            if let Some(keep) = &keep
                && (entry.repository != keep.repository_dir || entry.component != keep.component)
            {
                continue;
            }
            match template_prune_identity(&entry) {
                Ok((repository, key, marker)) => {
                    valid_templates.push((entry, repository, key, marker));
                }
                Err(_) if in_use.contains(&entry.path) => {}
                Err(reason) => report.kept.push((entry.path, reason)),
            }
        }
        // The newest templates of each component are kept: `keep` in a
        // keep-N prune, otherwise the largest `template_keep` its markers
        // recorded. They count whether or not they are in use; the use check
        // still keeps any older one a live environment relies on.
        valid_templates.sort_by(|a, b| {
            (&a.0.repository, &a.0.component)
                .cmp(&(&b.0.repository, &b.0.component))
                .then_with(|| b.3.created_at.cmp(&a.3.created_at))
                .then_with(|| b.2.cmp(&a.2))
        });
        let mut protect = std::collections::BTreeMap::<(String, String), usize>::new();
        for (entry, _, _, marker) in &valid_templates {
            let wanted = match &keep {
                Some(keep) => keep.keep,
                None => marker.keep.unwrap_or(0),
            };
            let slot = protect
                .entry((entry.repository.clone(), entry.component.clone()))
                .or_default();
            *slot = (*slot).max(wanted);
        }
        let mut seen = std::collections::BTreeMap::<(String, String), usize>::new();
        valid_templates.retain(|(entry, ..)| {
            let group = (entry.repository.clone(), entry.component.clone());
            let rank = seen.entry(group.clone()).or_default();
            *rank += 1;
            let newest = protect.get(&group).copied().unwrap_or(0);
            if *rank <= newest {
                report
                    .kept
                    .push((entry.path.clone(), format!("among the newest {newest}")));
                false
            } else if in_use.contains(&entry.path) {
                if keep.is_some() {
                    report.kept.push((entry.path.clone(), "in use".into()));
                }
                false
            } else {
                true
            }
        });
        let mut prune_log = if valid_templates.is_empty() {
            None
        } else {
            match crate::resources::cache_gc_fs::open_prune_log(
                &self.root,
                &cache_root,
                cache_identity,
                super::super::logs::LOG_CAP_BYTES,
            ) {
                Ok(log) => Some(log),
                Err(error) => {
                    report.refused = Some(error.to_string());
                    return report;
                }
            }
        };

        for (entry, repository, key, marker) in valid_templates {
            let wait = PRUNE_WAIT;
            let root = self.root.clone();
            let cache_root_for_delete = cache_root.clone();
            let expected_contents = entry.bytes.clone();
            let marker_name = entry.marker_name.clone();
            let repository_dir = entry.repository.clone();
            let component = entry.component.clone();
            let entry_path = entry.path.clone();
            let parent_identity = entry.parent_identity;
            let marker_identity = entry.identity;
            let label = "template_destroy".to_string();
            let hook_timeout = self.hook_timeout;
            let outcome = self.exclusive(&repository, &key, wait, |this| {
                let latest_use =
                    entries_in_use_until(&this.store, &this.root, cache_gc_deadline(None))?;
                if latest_use.contains(&entry_path) {
                    return Err("in use".to_string());
                }
                let log = prune_log
                    .as_mut()
                    .ok_or_else(|| "secure prune log is unavailable".to_string())?;
                let marker_for_hook = marker.clone();
                crate::resources::cache_gc_fs::remove_template_marker(
                    &root,
                    &cache_root_for_delete,
                    cache_identity,
                    &repository_dir,
                    &component,
                    &marker_name,
                    parent_identity,
                    marker_identity,
                    &expected_contents,
                    move |directory_fd, _contents| {
                        let mut vars = marker_for_hook.env.clone();
                        vars.insert(
                            TEMPLATE_ID_VARIABLE.into(),
                            marker_for_hook.template_id.clone(),
                        );
                        run_hook_in_directory_fd(
                            &label,
                            &marker_for_hook.template_destroy,
                            directory_fd,
                            &marker_for_hook.pass_env,
                            &vars,
                            log,
                            hook_timeout,
                        )
                        .map(|_| ())
                        .map_err(|error| format!("template_destroy failed: {error}"))
                    },
                    None,
                )
                .map(|outcome| {
                    matches!(
                        outcome,
                        crate::resources::cache_gc_fs::DeleteOutcome::Removed
                    )
                })
                .map_err(|error| error.to_string())
            });
            match outcome.unwrap_or_else(|| Err("being built or used right now".into())) {
                Ok(true) => report.evicted.push(entry.path),
                Ok(false) => report.evicted.push(entry.path),
                Err(reason) => report.kept.push((entry.path, reason)),
            }
        }

        if keep.is_some() {
            return report;
        }
        let budget = budget_bytes();
        let mut bytes_evicted = 0_u64;
        for entry in build_entries {
            if !all && total <= budget {
                break;
            }
            if in_use.contains(&entry.path) {
                continue;
            }
            match self.evict_build_entry(&entry, &cache_root, cache_identity) {
                Ok(()) => {
                    total = total.saturating_sub(entry.bytes);
                    bytes_evicted = bytes_evicted.saturating_add(entry.bytes);
                    report.evicted.push(entry.path);
                }
                Err(reason) => report.kept.push((entry.path, reason)),
            }
        }
        attach_prune_counters("env_cache_prune", &report, bytes_evicted);
        report
    }
}
