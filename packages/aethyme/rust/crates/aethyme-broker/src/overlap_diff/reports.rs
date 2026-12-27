//! Empty, unavailable and capped reports.

use super::*;

pub(super) fn empty_report(request: &HolderRequest) -> OverlapChanges {
    OverlapChanges {
        state: OverlapChangesState::Unavailable,
        notice: OVERLAP_NOTICE,
        session_id: request.session_id,
        paths: request.paths.clone(),
        base: None,
        committed: None,
        uncommitted: None,
        untracked: Vec::new(),
        omitted_lines: 0,
        see_all: None,
        task: None,
        reason: None,
        digest: None,
    }
}

pub(super) fn unavailable(request: &HolderRequest, reason: String) -> OverlapChanges {
    let mut report = empty_report(request);
    report.reason = Some(reason);
    report
}

pub(super) fn see_all_command(worktree: &str, base: &str, paths: &[String]) -> String {
    let quoted: Vec<String> = paths
        .iter()
        .map(|path| crate::broker::shell_quote(path))
        .collect();
    format!(
        "git -C {} diff {base} -- {}",
        crate::broker::shell_quote(worktree),
        quoted.join(" ")
    )
}

/// The diff's first lines per file, within what is left of `budget`. Everything
/// else is counted in `omitted`. Secrets are cut line by line, so one credential
/// costs its own line and not the rest of the file.
pub(super) fn cap_diff(diff: &str, budget: &mut usize, omitted: &mut usize) -> Option<String> {
    if diff.trim().is_empty() {
        return None;
    }
    let mut shown = Vec::new();
    let mut in_file = 0;
    let mut withheld = false;
    let mut in_private_key = false;
    for line in diff.lines() {
        let header = line.starts_with("diff --git ");
        if header {
            in_file = 0;
            withheld = secret_path_in_header(line);
            // A key cut off by a hunk or a file boundary ends with its file.
            in_private_key = false;
        }
        if withheld && !header {
            *omitted += 1;
            continue;
        }
        if in_private_key {
            in_private_key = !crate::text_redaction::closes_key_block(line);
            *omitted += 1;
            continue;
        }
        in_private_key = crate::text_redaction::opens_private_key(line);
        if in_file >= MAX_LINES_PER_FILE || *budget == 0 {
            *omitted += 1;
            continue;
        }
        in_file += 1;
        *budget -= 1;
        if withheld {
            shown.push(format!("{line} {WITHHELD}"));
            continue;
        }
        let line = crate::text_redaction::redact_secrets(line);
        let mut chars = line.chars();
        let mut kept: String = chars.by_ref().take(MAX_CHARS_PER_LINE).collect();
        if chars.next().is_some() {
            kept.push_str(" [line cut]");
        }
        shown.push(kept);
    }
    (!shown.is_empty()).then(|| shown.join("\n"))
}
