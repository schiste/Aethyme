//! Footprints and the proposed pool limits.

use super::{Calibration, MIN_SAMPLES, ProfileFootprint, host_memory_bytes};
use crate::environments::spec::{EnvironmentsFile, PoolScope};
use std::collections::BTreeMap;

fn percentile(sorted: &[u64], p: f64) -> u64 {
    let index = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[index.min(sorted.len() - 1)]
}

/// Propose units and pool limits from footprints. A unit is the smallest
/// calibrated profile's p95; a pool's limit is how many such units fit in
/// `fraction` of RAM minus the engine VM, so the sum of p95 footprints of a
/// full pool stays within it.
pub fn calibrate(
    file: &EnvironmentsFile,
    history: &BTreeMap<String, Vec<u64>>,
    host_memory_bytes: u64,
    engine_vm: Option<(String, u64)>,
    ram_fraction: f64,
) -> Result<Calibration, String> {
    let mut profiles = Vec::new();
    let mut insufficient = Vec::new();
    for profile in &file.profiles {
        let mut values = history.get(&profile.name).cloned().unwrap_or_default();
        values.sort_unstable();
        if values.len() < MIN_SAMPLES {
            insufficient.push(profile.name.clone());
            profiles.push(ProfileFootprint {
                profile: profile.name.clone(),
                samples: values.len(),
                p50_bytes: None,
                p95_bytes: None,
                peak_bytes: None,
                proposed_units: None,
            });
            continue;
        }
        profiles.push(ProfileFootprint {
            profile: profile.name.clone(),
            samples: values.len(),
            p50_bytes: Some(percentile(&values, 0.5)),
            p95_bytes: Some(percentile(&values, 0.95)),
            peak_bytes: values.last().copied(),
            proposed_units: None,
        });
    }
    // A unit is sized by the smallest profile that consumes pool capacity;
    // zero-unit profiles (static, hooks-only) must not shrink it.
    let consumes = |name: &str| file.profiles.iter().any(|p| p.name == name && p.units > 0);
    let unit_bytes = profiles
        .iter()
        .filter(|p| consumes(&p.profile))
        .filter_map(|p| p.p95_bytes)
        .filter(|b| *b > 0)
        .min()
        .ok_or_else(|| {
            format!(
                "insufficient history: every profile has fewer than {MIN_SAMPLES} samples ({})",
                insufficient.join(", ")
            )
        })?;
    let vm = engine_vm.as_ref().map_or(0, |(_, bytes)| *bytes);
    let budget_bytes = ((host_memory_bytes as f64 * ram_fraction) as u64).saturating_sub(vm);
    let thin: Vec<&str> = insufficient
        .iter()
        .map(String::as_str)
        .filter(|name| consumes(name))
        .collect();
    let withheld = if !thin.is_empty() {
        Some(format!(
            "capacity-consuming profile(s) {} have fewer than {MIN_SAMPLES} samples",
            thin.join(", ")
        ))
    } else if budget_bytes < unit_bytes {
        Some(format!(
            "the budget ({budget_bytes} bytes after the engine VM) is smaller than one unit ({unit_bytes} bytes)"
        ))
    } else {
        None
    };
    let mut pools = BTreeMap::new();
    if withheld.is_none() {
        for footprint in &mut profiles {
            footprint.proposed_units = footprint
                .p95_bytes
                .filter(|_| consumes(&footprint.profile))
                .map(|p95| p95.div_ceil(unit_bytes).max(1) as u32);
        }
        // Every repository pool may be full at once: they share the budget.
        let repository_pools: Vec<&String> = file
            .pools
            .iter()
            .filter(|(_, pool)| pool.scope == PoolScope::Repository)
            .map(|(name, _)| name)
            .collect();
        let share = budget_bytes / repository_pools.len().max(1) as u64;
        for name in repository_pools {
            pools.insert(name.clone(), (share / unit_bytes).max(1) as u32);
        }
    }
    Ok(Calibration {
        host_memory_bytes,
        engine_vm,
        ram_fraction,
        budget_bytes,
        unit_bytes,
        profiles,
        pools,
        insufficient,
        withheld,
    })
}

/// The environments file rewritten with the proposal, as a unified diff.
/// Only `units = ` in profile tables and `limit = ` in pool tables change.
pub fn proposal_diff(
    original: &str,
    calibration: Option<&Calibration>,
    budgets: &[super::super::budgets::BudgetProposal],
) -> String {
    let units: BTreeMap<&str, u32> = calibration
        .map(|c| c.profiles.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|p| p.proposed_units.map(|u| (p.profile.as_str(), u)))
        .collect();
    let pools = calibration.map(|c| &c.pools);
    // Budget keys may be bare (`park = 15`) or quoted (`"up.backend" = 30`).
    let budget = |section: &str, key: &str| {
        let unit = match section {
            "[budgets.seconds]" => "seconds",
            "[budgets.memory_mib]" => "memory_mib",
            _ => return None,
        };
        let key = key.trim_matches('"');
        budgets
            .iter()
            .find(|p| p.unit == unit && p.key == key)
            .map(|p| p.proposed)
    };
    let mut section = String::new();
    let mut profile: Option<String> = None;
    let mut rewritten = String::with_capacity(original.len());
    for line in original.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            section = trimmed.to_string();
            if trimmed == "[[profiles]]" {
                profile = None;
            }
        }
        if section == "[[profiles]]"
            && let Some(name) = trimmed
                .strip_prefix("name")
                .map(str::trim_start)
                .and_then(|rest| rest.strip_prefix('='))
        {
            profile = Some(name.trim().trim_matches('"').to_string());
        }
        let key = trimmed.split('=').next().unwrap_or_default().trim();
        let replaced = if section == "[[profiles]]" && key == "units" {
            profile
                .as_deref()
                .and_then(|p| units.get(p))
                .map(|u| format!("units = {u}"))
        } else if key == "limit"
            && let Some(pool) = section
                .strip_prefix("[pools.")
                .and_then(|s| s.strip_suffix(']'))
        {
            pools
                .and_then(|pools| pools.get(pool))
                .map(|l| format!("limit = {l}"))
        } else if let Some(proposed) = budget(&section, key) {
            let indent = &line[..line.len() - line.trim_start().len()];
            Some(format!("{indent}{key} = {proposed}"))
        } else {
            None
        };
        rewritten.push_str(replaced.as_deref().unwrap_or(line));
        rewritten.push('\n');
    }
    similar::TextDiff::from_lines(original, &rewritten)
        .unified_diff()
        .header(
            ".aethyme/environments.toml",
            ".aethyme/environments.toml (proposed)",
        )
        .to_string()
}
