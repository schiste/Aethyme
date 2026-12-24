//! Summary and pull request size report.

use super::*;

/// One line for the owned comment.
pub fn summary_line(classification: &ChangeClassification) -> String {
    let signals = classification.signals.set_names();
    let mut line = format!(
        "Size **{}** ({} files, +{}/−{}); risk **{}**",
        classification.tier.as_str(),
        classification.size.files_changed,
        classification.size.lines_added,
        classification.size.lines_deleted,
        classification.risk
    );
    if !signals.is_empty() {
        line.push_str(&format!(" — signals: {}", signals.join(", ")));
    }
    if !classification.signals.unknown.is_empty() {
        line.push_str(&format!(
            " (not determined: {})",
            classification.signals.unknown.join(", ")
        ));
    }
    line
}

impl PrSizeReport {
    /// Bind raw totals from the same diff used for classification. Policy
    /// thresholds continue to apply to the existing filtered review counts.
    pub fn with_diff_totals(mut self, files: &[ChangedFile]) -> Self {
        let unique: BTreeMap<&str, &ChangedFile> = files
            .iter()
            .map(|file| (file.path.as_str(), file))
            .collect();
        self.diff_totals = Some(PrDiffTotals {
            files: unique.len() as u64,
            changed_lines: unique
                .values()
                .map(|file| match (file.added, file.deleted) {
                    (Some(added), Some(deleted)) => added + deleted,
                    _ => 0,
                })
                .sum(),
        });
        self
    }
}

/// Compare a change against `[review] pr_size`.
pub fn pr_size_report(
    policy: &ChangeClassificationPolicy,
    classification: &ChangeClassification,
) -> PrSizeReport {
    PrSizeReport {
        max_files: policy.pr_size.max_files,
        max_changed_lines: policy.pr_size.max_changed_lines,
        files: classification.size.files_changed,
        changed_lines: classification.size.churn,
        over_threshold: classification.tier == SizeTier::Large,
        level: policy.pr_size_level,
        configured: policy.pr_size_configured,
        excluded: classification.size.excluded.clone(),
        diff_totals: None,
    }
}
