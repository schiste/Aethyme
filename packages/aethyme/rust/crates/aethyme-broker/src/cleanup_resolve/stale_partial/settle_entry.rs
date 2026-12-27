//! Settling the staging directories left behind.

use super::*;

/// The files and directories of a staging directory, relative to it; every
/// directory comes before the directories in it.
#[derive(Debug, Default)]
pub(in super::super) struct StagingTree {
    pub(super) files: std::collections::BTreeSet<PathBuf>,
    pub(super) directories: Vec<PathBuf>,
}

/// How long settling staging this apply does not use may take.
const SPARE_STAGING_BUDGET: Duration = Duration::from_secs(10);

/// It is not started with less time than this.
const SPARE_STAGING_MINIMUM: Duration = Duration::from_secs(1);

/// The staging name this apply uses, after removing earlier staging of the
/// same checkout that holds nothing the checkout does not. The caller holds
/// the session's retirement lock, so nothing is writing any of it.
pub(in super::super) fn settle_retirement_staging(
    repository: &GitRepo,
    archive_root: &Path,
    plan: &CleanupResolvePlan,
    deadline: Option<Instant>,
) -> Result<String, String> {
    let names = retirement_staging_names(plan.session_id);
    let mut kept = Vec::new();
    for (index, name) in names.iter().enumerate() {
        match settle_one(repository, &archive_root.join(name), plan, deadline, false)? {
            Staging::Use => {
                settle_spare_staging(
                    repository,
                    archive_root,
                    plan,
                    deadline,
                    &names[index + 1..],
                );
                return Ok(name.clone());
            }
            Staging::Kept(reason) => kept.push(format!("{name}: {reason}")),
        }
    }
    Err(format!(
        "staging of earlier states of this checkout was retained in both staging places: {}. Both are plain copies under the archive root: copy back what only they hold from untracked/ and ignored/ and remove the directory, or archive the checkout without them with `aethyme broker finish cleanup resolve {} --archive`",
        kept.join("; "),
        plan.session_id
    ))
}

/// Remove what is proven in staging this apply does not use. Best effort: a
/// failure keeps it and changes nothing for the apply.
pub(in super::super) fn settle_spare_staging(
    repository: &GitRepo,
    archive_root: &Path,
    plan: &CleanupResolvePlan,
    deadline: Option<Instant>,
    names: &[String],
) {
    let Some(deadline) = spare_deadline(Instant::now(), effective_archive_deadline(deadline))
    else {
        return;
    };
    for name in names {
        let _ = settle_one(
            repository,
            &archive_root.join(name),
            plan,
            Some(deadline),
            true,
        );
    }
}

/// When settling spare staging has to stop, if it may start: the apply's own
/// reserve is never spent on it.
pub(in super::super) fn spare_deadline(
    now: Instant,
    operation: Option<Instant>,
) -> Option<Instant> {
    let budget = now + SPARE_STAGING_BUDGET;
    let deadline = match operation {
        Some(operation) => operation
            .checked_sub(AUTO_COMPACTION_STAGING_RESERVE)?
            .min(budget),
        None => budget,
    };
    (deadline.saturating_duration_since(now) >= SPARE_STAGING_MINIMUM).then_some(deadline)
}
