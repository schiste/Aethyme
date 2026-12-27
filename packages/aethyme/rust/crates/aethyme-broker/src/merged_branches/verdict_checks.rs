//! Whether one branch may be deleted.

use super::*;

/// The deletion rule, as a pure function.
pub(crate) fn judge(facts: BranchFacts) -> Verdict {
    if facts.session_not_cleaned {
        return Verdict::Keep("session_not_cleaned");
    }
    if facts.checked_out {
        return Verdict::Keep("checked_out");
    }
    if facts.recovery_archive {
        return Verdict::Keep("recovery_archive");
    }
    match facts.merged {
        Some(true) => Verdict::Delete,
        Some(false) => Verdict::Keep("unmerged"),
        None => Verdict::Keep("unknown"),
    }
}

/// `[cleanup] delete_merged_session_branches` (default true).
pub(crate) fn enabled(main_root: &Path) -> bool {
    let Ok(Some((_, text))) = crate::cleanup_config::cleanup_config_toml(main_root) else {
        return true;
    };
    toml::from_str::<toml::Value>(&text)
        .ok()
        .and_then(|root| {
            root.get("cleanup")
                .and_then(|cleanup| cleanup.get("delete_merged_session_branches"))
                .and_then(toml::Value::as_bool)
        })
        .unwrap_or(true)
}
