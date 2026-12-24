//! Choosing the profile to run.

use crate::environments::cli::{Failure, Options, environment_failure};
use crate::environments::lifecycle::Lifecycle;
use crate::exit_status;

/// The profile `env up` brings up: the inferred minimum unless `--profile`
/// asks for one. Lower than the minimum is refused with the firing rules;
/// higher needs `--reason`.
pub(in crate::environments) fn choose_profile(
    file: &super::super::spec::EnvironmentsFile,
    inference: &super::super::infer::Inference,
    options: &Options,
) -> Result<String, Failure> {
    let Some(requested) = options.profile.as_deref() else {
        return Ok(inference.minimum.clone());
    };
    let rank = super::super::infer::profile_rank(file, requested).ok_or_else(|| Failure {
        code: "unknown_profile",
        message: format!("profile {requested:?} is not declared"),
        next_action: "pass --profile with a declared profile".into(),
        exit: exit_status::USAGE,
    })?;
    if rank < inference.rank {
        let rules: Vec<String> = inference
            .fired
            .iter()
            .map(|f| format!("{} -> {} ({})", f.rule, f.min_profile, f.paths.join(", ")))
            .collect();
        return Err(Failure {
            code: "below_inferred_minimum",
            message: format!(
                "profile {requested} is below the inferred minimum {}; rules fired: {}",
                inference.minimum,
                rules.join("; ")
            ),
            next_action: format!(
                "use --profile {} (or higher); if a rule is wrong, change [[rules]] in environments.toml",
                inference.minimum
            ),
            exit: exit_status::REFUSED,
        });
    }
    if rank > inference.rank
        && options
            .reason
            .as_deref()
            .is_none_or(|r| r.trim().is_empty())
    {
        return Err(Failure {
            code: "reason_required",
            message: format!(
                "profile {requested} is above the inferred minimum {}; say why",
                inference.minimum
            ),
            next_action: format!(
                "rerun with --reason \"...\", or use --profile {}",
                inference.minimum
            ),
            exit: exit_status::USAGE,
        });
    }
    Ok(requested.to_string())
}

/// This worktree's environments that keep their worktree, with their rank.
fn worktree_environments(
    lifecycle: &Lifecycle,
    worktree: &std::path::Path,
    file: &super::super::spec::EnvironmentsFile,
) -> Result<Vec<(super::super::store::EnvironmentRecord, u32)>, Failure> {
    let fingerprint = crate::console::worktree_fingerprint(worktree);
    Ok(lifecycle
        .store
        .list(None)
        .map_err(|error| environment_failure(error.to_string()))?
        .into_iter()
        .filter(|r| r.worktree_fingerprint == fingerprint && r.phase.retains_worktree())
        .filter_map(|r| super::super::infer::profile_rank(file, &r.profile).map(|rank| (r, rank)))
        .collect())
}

/// The highest profile among this worktree's environments, when it already
/// meets the inferred minimum.
pub(super) fn existing_at_or_above(
    lifecycle: &Lifecycle,
    worktree: &std::path::Path,
    file: &super::super::spec::EnvironmentsFile,
    inference: &super::super::infer::Inference,
) -> Result<Option<String>, Failure> {
    Ok(worktree_environments(lifecycle, worktree, file)?
        .into_iter()
        .filter(|(_, rank)| *rank >= inference.rank)
        .max_by_key(|(_, rank)| *rank)
        .map(|(record, _)| record.profile))
}

/// Retire this worktree's environments ranked below the inferred minimum,
/// once the new one is up. A pinned or busy environment, or one mid
/// transition, is kept and reported, never torn down under its user.
pub(in crate::environments) fn replace_below_minimum(
    lifecycle: &mut Lifecycle,
    worktree: &std::path::Path,
    file: &super::super::spec::EnvironmentsFile,
    inference: &super::super::infer::Inference,
) -> (Vec<String>, Vec<(String, String)>) {
    let below = match worktree_environments(lifecycle, worktree, file) {
        Ok(found) => found,
        Err(failure) => {
            return (Vec::new(), vec![("*".into(), failure.message)]);
        }
    };
    let now = super::super::activity::now_ms();
    let mut replaced = Vec::new();
    let mut kept = Vec::new();
    for (record, rank) in below {
        if rank >= inference.rank {
            continue;
        }
        let why = if record.pinned_until.is_some_and(|until| until > now) {
            Some("pinned".to_string())
        } else if super::super::activity::has_live_busy_marker(&lifecycle.root, &record.env_id) {
            Some("busy (`env exec` running)".to_string())
        } else if !matches!(
            record.phase,
            super::super::store::EnvironmentPhase::Active
                | super::super::store::EnvironmentPhase::Parked
        ) {
            Some(format!("{} (mid transition)", record.phase.as_str()))
        } else {
            None
        };
        if let Some(why) = why {
            kept.push((record.env_id, why));
            continue;
        }
        match lifecycle.down(&record.env_id, None) {
            Ok(_) => replaced.push(record.env_id),
            Err(error) => kept.push((record.env_id, error.to_string())),
        }
    }
    (replaced, kept)
}
