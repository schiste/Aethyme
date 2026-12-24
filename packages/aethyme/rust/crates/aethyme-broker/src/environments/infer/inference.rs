//! Inferring a profile from changed paths.

use super::{
    BelowMinimum, FiredRule, Inference, RangeReport, changed_paths, git, name_status_paths,
    profile_rank, rank_of, rule_set,
};
use crate::environments::compile::default_profile_name;
use crate::environments::spec::EnvironmentsFile;
use crate::environments::validate::effective_rank;
use std::collections::BTreeMap;
use std::path::Path;

pub fn infer(file: &EnvironmentsFile, paths: &[String]) -> Result<Inference, String> {
    let fallback = default_profile_name(file).ok_or("no profiles are declared")?;
    let mut minimum = (
        rank_of(file, fallback).ok_or("default profile is not declared")?,
        fallback.to_string(),
    );
    let mut fired = Vec::new();
    let mut matched = vec![false; paths.len()];
    for rule in &file.rules {
        let set = rule_set(&rule.paths)?;
        let exclude = rule_set(&rule.exclude)?;
        let hits: Vec<String> = paths
            .iter()
            .enumerate()
            .filter(|(_, path)| set.is_match(path.as_str()) && !exclude.is_match(path.as_str()))
            .map(|(index, path)| {
                matched[index] = true;
                path.clone()
            })
            .collect();
        if hits.is_empty() {
            continue;
        }
        let rank = rank_of(file, &rule.min_profile).ok_or_else(|| {
            format!(
                "rule {} names unknown profile {}",
                rule.name, rule.min_profile
            )
        })?;
        if rank > minimum.0 {
            minimum = (rank, rule.min_profile.clone());
        }
        fired.push(FiredRule {
            rule: rule.name.clone(),
            min_profile: rule.min_profile.clone(),
            reason: rule.reason.clone(),
            paths: hits,
        });
    }
    let unmatched = paths
        .iter()
        .zip(&matched)
        .filter(|(_, matched)| !**matched)
        .map(|(path, _)| path.clone())
        .collect();
    Ok(Inference {
        minimum: minimum.1,
        rank: minimum.0,
        fired,
        unmatched,
        changed: paths.len(),
    })
}

/// Evaluate the rules for every commit in `range`, for tuning.
pub fn infer_range(
    worktree: &Path,
    file: &EnvironmentsFile,
    range: &str,
) -> Result<RangeReport, String> {
    let commits = git(worktree, &["rev-list", range])?;
    let mut profiles: BTreeMap<String, usize> = BTreeMap::new();
    let mut rule_counts: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    let mut count = 0;
    for commit in commits.lines().filter(|l| !l.is_empty()) {
        let paths = name_status_paths(&git(
            worktree,
            &[
                "diff-tree",
                "--root",
                "--no-commit-id",
                "--name-status",
                "-z",
                "-r",
                "-M",
                // A merge is compared with its first parent, so it counts
                // what it brought in rather than nothing.
                "--diff-merges=first-parent",
                commit,
            ],
        )?);
        let inference = infer(file, &paths)?;
        *profiles.entry(inference.minimum.clone()).or_default() += 1;
        for fired in &inference.fired {
            *rule_counts
                .entry(fired.min_profile.clone())
                .or_default()
                .entry(fired.rule.clone())
                .or_default() += 1;
        }
        count += 1;
    }
    let top_rule = rule_counts
        .into_iter()
        .filter_map(|(profile, rules)| {
            rules
                .into_iter()
                .max_by_key(|(_, n)| *n)
                .map(|(rule, _)| (profile, rule))
        })
        .collect();
    Ok(RangeReport {
        commits: count,
        profiles,
        top_rule,
    })
}

/// Every live environment of `sessions` (id, worktree) ranked below the
/// minimum its worktree's changes infer. Only inspect the diff when a
/// declared profile can outrank the worktree's best live environment.
/// Best effort: a worktree whose environments file is missing or invalid, or
/// whose diff cannot be read, is skipped (`env status` reports those).
pub fn below_minimum(
    store: &super::super::store::EnvironmentStore,
    sessions: &[(i64, std::path::PathBuf)],
) -> Vec<BelowMinimum> {
    let Ok(records) = store.list(None) else {
        return Vec::new();
    };
    let live: Vec<_> = records
        .into_iter()
        .filter(|r| r.phase.retains_worktree())
        .filter(|r| {
            matches!(
                r.owner,
                super::super::compile::EnvironmentOwner::Worktree { .. }
            )
        })
        .collect();
    let mut found = Vec::new();
    for (session_id, worktree) in sessions {
        let fingerprint = crate::console::worktree_fingerprint(worktree);
        let mine: Vec<_> = live
            .iter()
            .filter(|r| r.worktree_fingerprint == fingerprint)
            .collect();
        if mine.is_empty() {
            continue;
        }
        let Ok(Some(loaded)) = super::super::load_repository_file(worktree) else {
            continue;
        };
        let Ok(file) = loaded.value else {
            continue;
        };
        // Each worktree is judged by its best environment: a cheaper one kept
        // beside one that meets the minimum is not a problem to report.
        let best = mine
            .iter()
            .filter_map(|r| profile_rank(&file, &r.profile).map(|rank| (rank, *r)))
            .max_by_key(|(rank, _)| *rank);
        let Some((rank, record)) = best else {
            continue;
        };
        // Inference can only select a declared profile, including its
        // default. A tie cannot produce a below-minimum warning.
        if !file
            .profiles
            .iter()
            .enumerate()
            .any(|(index, profile)| effective_rank(index, profile) > rank)
        {
            crate::phase_telemetry::add("status_environment_max_rank", std::time::Duration::ZERO);
            continue;
        }
        let changed = {
            let _span = crate::phase_telemetry::span("status_environment_changed_paths");
            changed_paths(worktree)
        };
        let Ok((_, changed)) = changed else {
            continue;
        };
        let Ok(inference) = infer(&file, &changed) else {
            continue;
        };
        if rank < inference.rank {
            found.push(BelowMinimum {
                session_id: *session_id,
                env_id: record.env_id.clone(),
                profile: record.profile.clone(),
                minimum: inference.minimum.clone(),
                rules: inference
                    .fired
                    .iter()
                    .map(|f| format!("{} -> {} ({})", f.rule, f.min_profile, f.paths.join(", ")))
                    .collect(),
            });
        }
    }
    found
}
