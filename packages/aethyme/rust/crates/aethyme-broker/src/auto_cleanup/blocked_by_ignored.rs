//! Naming the ignored content that keeps checkouts.

use super::*;

/// One ignored root that keeps closed checkouts, aggregated across every
/// remembered keep verdict.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BlockedByIgnored {
    /// The ignored path relative to the checkout; a directory ends in `/`.
    pub name: String,
    /// Closed checkouts it keeps.
    pub checkouts: usize,
    /// The `.aethyme/config.toml` line that would declare it regenerable:
    /// the directory itself, or for a standalone file its exact path as a
    /// glob. The repository decides: configure it only when the path holds
    /// nothing but output its tools regenerate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_line: Option<String>,
    /// Why no configuration line can release this standalone file (a
    /// protected name, or a path a pattern cannot name on its own). Absent
    /// whenever `config_line` is present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_refusal: Option<String>,
}

/// Aggregate remembered keep verdicts whose checkout still exists.
pub(super) fn blocked_by_ignored_from_memo(memo: &KeepMemo) -> Vec<BlockedByIgnored> {
    let mut counts = std::collections::BTreeMap::<&str, usize>::new();
    for (worktree, entry) in &memo.entries {
        if !Path::new(worktree).is_dir() {
            continue;
        }
        for blocker in outermost_blockers(&entry.blockers) {
            *counts.entry(blocker).or_default() += 1;
        }
    }
    let mut rows = counts
        .into_iter()
        .map(|(name, checkouts)| {
            let (config_line, config_refusal) = match name.strip_suffix('/') {
                Some(directory) => (
                    Some(format!(
                        "[cleanup] regenerable = [{}]",
                        toml_string(directory)
                    )),
                    None,
                ),
                None => match regenerable_file_config_line(name) {
                    Ok(line) => (Some(line), None),
                    Err(refusal) => (None, Some(refusal)),
                },
            };
            BlockedByIgnored {
                name: name.to_string(),
                checkouts,
                config_line,
                config_refusal,
            }
        })
        .collect::<Vec<_>>();
    rows.sort_by(|left, right| {
        right
            .checkouts
            .cmp(&left.checkouts)
            .then_with(|| left.name.cmp(&right.name))
    });
    rows.truncate(BLOCKED_BY_IGNORED_LIMIT);
    rows
}

pub(super) fn toml_string(value: &str) -> String {
    toml::Value::String(value.to_string()).to_string()
}

/// What `broker start` says when the linked-checkout limit still refuses
/// after its removal pass: what that pass removed and kept, the top keep
/// codes, and the change that would release the most closed checkouts.
pub(crate) fn checkout_capacity_refusal_detail(report: Option<&AutoCleanupReport>) -> String {
    let Some(report) = report else {
        return "the removal pass could not run (another maintenance pass held the GC lock); retry shortly or run `aethyme broker gc sweep --json`".into();
    };
    let mut codes = std::collections::BTreeMap::<&str, usize>::new();
    for kept in &report.kept {
        let code = if kept.code.is_empty() {
            kept_reason_code(&kept.reason)
        } else {
            kept.code.as_str()
        };
        *codes.entry(code).or_default() += 1;
    }
    let mut codes = codes.into_iter().collect::<Vec<_>>();
    codes.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(right.0)));
    let top = codes
        .iter()
        .take(3)
        .map(|(code, count)| format!("{code} {count}"))
        .collect::<Vec<_>>();
    let mut detail = format!(
        "the removal pass removed {} closed checkout(s), kept {}{}, deferred {}",
        report.removed.len(),
        report.kept.len(),
        if top.is_empty() {
            String::new()
        } else {
            format!(" ({})", top.join(", "))
        },
        report.deferred
    );
    if let Some(blocked) = report.blocked_by_ignored.first() {
        match (&blocked.config_line, &blocked.config_refusal) {
            (Some(line), _) => detail.push_str(&format!(
                "; ignored {} keeps {} closed checkout(s): if it holds only regenerable output, adding `{line}` to .aethyme/config.toml releases them",
                blocked.name, blocked.checkouts
            )),
            (None, refusal) => detail.push_str(&format!(
                "; ignored file {} keeps {} closed checkout(s): {}",
                blocked.name,
                blocked.checkouts,
                refusal.as_deref().unwrap_or("review and delete it")
            )),
        }
    } else if report.deferred > 0 {
        detail.push_str("; run `aethyme broker gc sweep --json` to continue the removal lap");
    }
    detail
}

/// `blocked_by_ignored` from the stored keep memo, for `broker status`.
pub(crate) fn blocked_by_ignored_from_meta(raw: Option<&str>) -> Vec<BlockedByIgnored> {
    blocked_by_ignored_from_memo(&decode_keep_memo(raw))
}
