//! Classifying each ignored entry as disposable or not.

use super::*;

/// Classification used by recovery archives, which preserve protected
/// standalone ignored files while still discarding policy-approved output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecoveryIgnoredClassification {
    /// An ignored directory root. Its contents stay opaque and are disposable
    /// under the existing cleanup policy.
    DisposableDirectory,
    /// A standalone path the current cleanup policy permits removing.
    DisposableOutput,
    /// A standalone path the policy protects and recovery must archive.
    Preserve(&'static str),
    /// Strict mode requires an explicit operator decision for every leftover.
    StrictRefusal,
}

/// Classify an entry from Git's ignored listing. Only recognized or explicitly
/// configured output directories are disposable. Unknown directories can hold
/// local data and must be preserved even when Git ignores them.
/// Strict mode keeps every ignored leftover for explicit operator cleanup.
pub(crate) fn classify_ignored_for_recovery(
    worktree: &Path,
    relative: &str,
    policy: &AutoCleanupPolicy,
) -> Result<RecoveryIgnoredClassification, String> {
    classify_ignored_entry(worktree, relative, policy).map(|(classification, _)| classification)
}

/// Which rule decided a standalone ignored entry, for phase counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum IgnoredEntryRule {
    /// Any rule other than the two below.
    Other,
    /// A configured `regenerable` glob released a standalone regular file.
    FilePattern,
    /// A configured `regenerable` glob named a protected standalone entry,
    /// which therefore stays.
    ProtectedRefusal,
}

/// [`classify_ignored_for_recovery`], with the rule that decided it.
pub(super) fn classify_ignored_entry(
    worktree: &Path,
    relative: &str,
    policy: &AutoCleanupPolicy,
) -> Result<(RecoveryIgnoredClassification, IgnoredEntryRule), String> {
    let other = |classification| (classification, IgnoredEntryRule::Other);
    // The linked JJ workspace's own bookkeeping, part of the checkout as
    // `.git` is, so not a leftover under strict mode either. Its commits live
    // in the main checkout's store, and Git status covers the files. Anything
    // JJ did not generate, or a store of its own, is judged below.
    if crate::vcs::is_workspace_metadata_path(relative)
        && crate::vcs::is_generated_workspace_metadata(worktree)
    {
        return Ok(other(if relative.ends_with('/') {
            RecoveryIgnoredClassification::DisposableDirectory
        } else {
            RecoveryIgnoredClassification::DisposableOutput
        }));
    }
    if policy.strict {
        return Ok(other(RecoveryIgnoredClassification::StrictRefusal));
    }
    let trimmed = relative.trim_end_matches('/');
    if trimmed.is_empty()
        || Path::new(trimmed)
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return Err(format!("invalid ignored path {relative:?}"));
    }
    let name = trimmed.rsplit('/').next().unwrap_or(trimmed);
    if (!relative.ends_with('/') && name == ".DS_Store")
        || crate::runtime_paths::is_broker_runtime_path(relative)
    {
        return Ok(other(RecoveryIgnoredClassification::DisposableOutput));
    }
    // Never follow a link: the entry is judged as the link itself.
    let metadata = std::fs::symlink_metadata(worktree.join(trimmed))
        .map_err(|error| format!("cannot stat ignored path {relative}: {error}"))?;
    // Aethyme's own deploy output, byte for byte, holds no user data. Anything
    // else at the same path (a merged or edited settings file) falls through
    // to the protection below with its existing reason.
    if unmodified_generated_artifact(worktree, trimmed, &metadata) {
        return Ok(other(if metadata.is_dir() {
            RecoveryIgnoredClassification::DisposableDirectory
        } else {
            RecoveryIgnoredClassification::DisposableOutput
        }));
    }
    // Git ignore rules do not prove a directory is regenerable. Do not walk
    // arbitrary ignored trees or follow symlinks: preserve unknown roots.
    if metadata.is_dir() {
        return Ok(other(
            if regenerable_dir(worktree, trimmed, policy).is_some() {
                RecoveryIgnoredClassification::DisposableDirectory
            } else {
                RecoveryIgnoredClassification::Preserve(
                    "is not a recognised build-output directory",
                )
            },
        ));
    }
    if let Some((enclosing, cargo_target)) = enclosing_regenerable(worktree, trimmed, policy) {
        // The entry itself matched: a link with a recognised dependency
        // name or one a configured glob names. Removal only unlinks it, but
        // a configured glob still never releases a protected name.
        if enclosing == trimmed && protected_ignored_path(trimmed) {
            return Ok((
                RecoveryIgnoredClassification::Preserve(PROTECTED_NAME_REASON),
                IgnoredEntryRule::ProtectedRefusal,
            ));
        }
        if trimmed.split('/').any(|component| component == ".aethyme") && !cargo_target {
            return Ok(other(RecoveryIgnoredClassification::Preserve(
                "holds Aethyme state",
            )));
        }
        // The policy declares this output disposable. Package fixtures routinely
        // contain keys, databases, dangling links and hundreds of thousands of files;
        // inspecting those contents both invents blockers and scales with the output.
        // Worktree removal unlinks symlinks; it never follows their targets.
        return Ok(other(RecoveryIgnoredClassification::DisposableOutput));
    }
    // A standalone regular file the repository names by its whole path. A
    // protected name stays whatever the configuration says.
    if !relative.ends_with('/') && metadata.is_file() && policy.configured_regenerable_file(trimmed)
    {
        return Ok(if protected_ignored_path(trimmed) {
            (
                RecoveryIgnoredClassification::Preserve(PROTECTED_NAME_REASON),
                IgnoredEntryRule::ProtectedRefusal,
            )
        } else {
            (
                RecoveryIgnoredClassification::DisposableOutput,
                IgnoredEntryRule::FilePattern,
            )
        });
    }
    Ok(other(RecoveryIgnoredClassification::Preserve(
        "is not inside a recognised build-output directory",
    )))
}

/// Cleanup's removal verdict remains conservative: only paths with an
/// explicit disposable classification pass.
pub(crate) fn classify_ignored(
    worktree: &Path,
    relative: &str,
    policy: &AutoCleanupPolicy,
) -> Result<(), String> {
    ignored_verdict(
        relative,
        classify_ignored_for_recovery(worktree, relative, policy)?,
    )
}

/// The removal verdict for one classified ignored entry.
pub(super) fn ignored_verdict(
    relative: &str,
    classification: RecoveryIgnoredClassification,
) -> Result<(), String> {
    match classification {
        RecoveryIgnoredClassification::DisposableDirectory
        | RecoveryIgnoredClassification::DisposableOutput => Ok(()),
        RecoveryIgnoredClassification::Preserve(reason) => {
            Err(format!("ignored path {relative} {reason}"))
        }
        RecoveryIgnoredClassification::StrictRefusal => Err(format!(
            "strict cleanup requires no ignored leftovers; remove {relative} manually or review an explicit discard"
        )),
    }
}
