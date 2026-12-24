//! The report section of a pull request body.

use super::*;

/// Add or replace the quality section in the one owned review comment.
pub fn merge_quality_report_section(
    existing_comment: Option<&str>,
    report: &QualityReport,
) -> String {
    let rendered = render_quality_report(report);
    let base = existing_comment.unwrap_or({
        // A report may arrive before the first review projection. Still create
        // the same single owned comment, so the next review sweep can edit it
        // in place rather than creating a second quality-only comment.
        "<!-- aethyme:review -->\n### Aethyme review\n"
    });
    replace_quality_report_section(base, &rendered)
}

/// Preserve a previously published quality section while a review projection
/// refreshes the rest of the owned comment.
pub fn preserve_quality_report_section(new_comment: &str, existing_comment: &str) -> String {
    let Some(section) = quality_report_section(existing_comment) else {
        return new_comment.to_string();
    };
    replace_quality_report_section(new_comment, section)
}

fn replace_quality_report_section(base: &str, section: &str) -> String {
    if let Some((start, end)) = quality_report_section_range(base) {
        let mut merged = String::with_capacity(base.len() + section.len());
        merged.push_str(&base[..start]);
        merged.push_str(section);
        merged.push_str(&base[end..]);
        return merged;
    }
    let mut merged = base.trim_end().to_string();
    merged.push_str("\n\n");
    merged.push_str(section.trim_start());
    if !merged.ends_with('\n') {
        merged.push('\n');
    }
    merged
}

fn quality_report_section(body: &str) -> Option<&str> {
    let (start, end) = quality_report_section_range(body)?;
    Some(&body[start..end])
}
