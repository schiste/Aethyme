//! Measuring a change and recording the outcome.

use super::*;

/// Measure the change `merge-base(base_ref, head)..head` in `root`.
pub fn measure_change(
    root: &Path,
    base_ref: &str,
    head: &str,
    policy: &FileRulesPolicy,
) -> Result<FileRuleReport, String> {
    let _span = crate::phase_telemetry::span("file_rules_measure");
    let base = git_text(root, &["merge-base", base_ref, head])?
        .trim()
        .to_string();
    let changed = {
        let _span = crate::phase_telemetry::span("file_rules_diff");
        // A lenient similarity and a high rename limit, so a moved and lightly
        // edited file keeps its base and is not judged as new.
        let numstat = git_text(
            root,
            &[
                "-c",
                RENAME_LIMIT,
                "diff",
                "--numstat",
                "-z",
                RENAME_SIMILARITY,
                &format!("{base}..{head}"),
            ],
        )?;
        crate::parse_numstat_z(&numstat)
    };
    let (checked, skipped): (Vec<_>, Vec<_>) = changed
        .into_iter()
        .partition(|file| policy.applies_to(&file.path) && !file.path.contains('\n'));
    let mut specs = Vec::new();
    for file in &checked {
        let old = file.old_path.as_deref().unwrap_or(&file.path);
        specs.push(format!("{head}:{}", file.path));
        specs.push(format!("{base}:{old}"));
    }
    let blobs = {
        let _span = crate::phase_telemetry::span("file_rules_read");
        read_blobs(root, &specs)?
    };
    let mut samples = Vec::new();
    let mut notices = Vec::new();
    {
        let _span = crate::phase_telemetry::span("file_rules_parse");
        let rust_measured = rust::enabled(policy.rust);
        for (file, pair) in checked.iter().zip(blobs.chunks(2)) {
            // Missing at the head: the change deleted it.
            let Some(head_source) = &pair[0] else {
                continue;
            };
            if head_source.len() > MAX_MEASURED_BYTES {
                notices.push(format!(
                    "{} is over 1 MiB; {FILE_RULES_TABLE} did not measure it.",
                    file.path
                ));
                continue;
            }
            let old = file.old_path.as_deref().unwrap_or(&file.path);
            samples.push(FileSample {
                path: file.path.clone(),
                old_path: file.old_path.clone(),
                base: pair[1]
                    .as_ref()
                    .map(|source| measure_source(old, source, rust_measured)),
                head: measure_source(&file.path, head_source, rust_measured),
            });
        }
    }
    let findings = evaluate(policy, &samples);
    let report = FileRuleReport {
        max_functions: policy.max_functions,
        functions_level: policy.functions_level,
        max_lines: policy.max_lines,
        lines_level: policy.lines_level,
        configured: policy.configured,
        base,
        head: head.to_string(),
        files_checked: samples.len() as u64,
        files_skipped: (skipped.len() + notices.len()) as u64,
        files_partial: samples.iter().filter(|s| s.head.partial).count() as u64,
        blocked: findings.iter().any(|f| f.severity == FileRuleLevel::Error),
        measured: true,
        findings,
        notices,
    };
    record_outcome(&report);
    Ok(report)
}

/// Counters for the command's metric line; no paths.
pub(super) fn record_outcome(report: &FileRuleReport) {
    let count = |severity| {
        report
            .findings
            .iter()
            .filter(|finding| finding.severity == severity)
            .count()
    };
    crate::phase_telemetry::attach(
        "file_rules",
        serde_json::json!({
            "files_checked": report.files_checked,
            "files_skipped": report.files_skipped,
            "files_partial": report.files_partial,
            "blocked": count(FileRuleLevel::Error),
            "warned": count(FileRuleLevel::Warning),
            "unmeasured": u64::from(!report.measured),
        }),
    );
}
