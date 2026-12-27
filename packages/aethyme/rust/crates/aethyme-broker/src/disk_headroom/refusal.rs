//! Refusing a gate run when the volume is short of space.

use super::*;

/// The refusal message for a gate that cannot safely start, or `None`.
///
/// Separated from the syscall so the decision is testable without a full disk.
///
/// The recovery it names is a broker subcommand, not a shell pipeline. This
/// message used to suggest `du -sh "$(aethyme broker paths worktrees)"/*/`,
/// and there is no `paths` subcommand -- so the substitution produced nothing
/// and the suggestion expanded to `du -sh /*/`, telling an operator who had
/// just run out of disk to walk the entire root filesystem (#167). A command
/// substitution inside a diagnostic fails open: when it is wrong the command
/// still runs, against something else. `gc plan` cannot be wrong that way, and
/// it reports reclaimable bytes per worktree rather than raw sizes.
pub fn refusal(available: Option<u64>, required: u64) -> Option<String> {
    refusal_with_gate_cache(available, required, None)
}

/// [`refusal`], naming this repository's gate cache and its measured size.
///
/// The gate cache sits under the per-user cache directory rather than in any
/// worktree, and on the host behind #295 it was the largest reclaimable item
/// on the disk -- 7.7 GiB, almost exactly the headroom the gates were refusing
/// for -- while this message pointed only at worktree build artefacts. Naming
/// it, with bytes, is what stops an operator from concluding that `gc plan`'s
/// total is everything there is.
pub fn refusal_with_gate_cache(
    available: Option<u64>,
    required: u64,
    gate_cache: Option<GateCacheUsage<'_>>,
) -> Option<String> {
    refusal_with_headroom_and_gate_cache(available, None, required, 0, gate_cache)
}

/// Refuse when either byte or inode headroom is known to be below its limit.
pub(crate) fn refusal_with_headroom(
    available_bytes: Option<u64>,
    available_inodes: Option<u64>,
    required_bytes: u64,
    required_inodes: u64,
) -> Option<String> {
    refusal_with_headroom_and_gate_cache(
        available_bytes,
        available_inodes,
        required_bytes,
        required_inodes,
        None,
    )
}

/// The headroom refusal with measured repository gate-cache usage.
pub(crate) fn refusal_with_headroom_and_gate_cache(
    available_bytes: Option<u64>,
    available_inodes: Option<u64>,
    required_bytes: u64,
    required_inodes: u64,
    gate_cache: Option<GateCacheUsage<'_>>,
) -> Option<String> {
    let bytes_low = available_bytes.is_some_and(|available| available < required_bytes);
    let inodes_low = available_inodes.is_some_and(|available| available < required_inodes);
    if !bytes_low && !inodes_low {
        return None;
    }

    let mut limits = Vec::new();
    if bytes_low {
        limits.push(format!(
            "{} free, {} required",
            gibibytes(available_bytes?),
            gibibytes(required_bytes)
        ));
    }
    if inodes_low {
        limits.push(format!(
            "{} inodes free, {} inodes required",
            available_inodes?, required_inodes
        ));
    }
    let capacity = limits.join("; ");
    let gate_cache = match gate_cache {
        Some(usage) if usage.total_bytes > 0 || usage.total_inodes > 0 => {
            let older_bytes = usage.total_bytes.saturating_sub(usage.active_bytes);
            let older_inodes = usage.total_inodes.saturating_sub(usage.active_inodes);
            format!(
                "\nThis repository's gate cache holds {} and {} inodes at {}: {} in {} ({} inodes), the cache this gate reuses, which gc plan keeps active; {} in older entries ({} inodes), which gc plan proposes beyond its budget once no gate holds them. gc plan --include-active-gate-cache proposes the active cache too, and the next gate then rebuilds it from scratch.",
                gibibytes(usage.total_bytes),
                usage.total_inodes,
                usage.root.display(),
                gibibytes(usage.active_bytes),
                usage.active_key,
                usage.active_inodes,
                gibibytes(older_bytes),
                older_inodes,
            )
        }
        _ => String::new(),
    };
    let mut message = format!(
        "refusing to start: {capacity}. A build that runs out of space or inodes does not report a useful disk error; it reports link failures, a corrupt incremental cache and unrelated test failures, and that verdict is then cached against this tree. Reclaim space and retry.\nBuild artefacts in finished session worktrees and the gate cache are usually the largest reclaimable sets, and the broker measures both:\n  aethyme broker gc plan"
    );
    message.push_str(&gate_cache);
    Some(message)
}
