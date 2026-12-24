//! Refusals and unavailable results.

use super::*;

impl ImportBoundaryFinding {
    /// The message a refused push or a failed check prints.
    pub fn refusal_message(&self, policy: &BoundaryPolicy) -> String {
        let mut lines = Vec::new();
        if self.status == ImportCheckStatus::Unknown {
            lines.push(format!(
                "this change could not be checked against [review.boundaries] `forbid_imports` in \
                 error mode: {}.",
                printable(self.unknown_reason.as_deref().unwrap_or("unknown"))
            ));
            lines.push(
                "A change that touches a resolution config, is very large, or contains a file the \
                 import reader cannot fully read is refused rather than passed unchecked. Split \
                 it, or exempt it. To exempt this change,"
                    .to_string(),
            );
        } else {
            lines.push(format!(
                "this pull request adds {} import(s) across a [review.boundaries] `forbid_imports` direction:",
                self.new_import_count
            ));
            for import in &self.new_imports {
                lines.push(format!(
                    "  {} ({}) imports {} ({}) [{}: `{}`]",
                    printable(&import.from),
                    printable(&import.from_group),
                    printable(&import.to),
                    printable(&import.to_group),
                    printable(&import.kind),
                    printable(&import.spec)
                ));
            }
            if self.new_import_count > self.new_imports.len() {
                lines.push(format!(
                    "  ... and {} more",
                    self.new_import_count - self.new_imports.len()
                ));
            }
            lines.push(
                "Only imports this change adds are reported; imports already on the default branch are not."
                    .to_string(),
            );
            lines.push(
                "Move the shared code to a `shared` path, or invert the dependency. To exempt this change,"
                    .to_string(),
            );
        }
        let label = policy
            .exempt_labels
            .first()
            .map(|label| format!("label the pull request `{}`, or ", printable(label)))
            .unwrap_or_default();
        lines.push(format!(
            "{label}add a `Boundary-Exempt: <reason>` trailer to a commit; the exemption is recorded."
        ));
        lines.join("\n")
    }
}

pub(super) fn unavailable(
    policy: &BoundaryPolicy,
    reason: String,
    map_commit: Option<String>,
    commits_behind: Option<u64>,
) -> ImportBoundaryFinding {
    ImportBoundaryFinding {
        status: ImportCheckStatus::Unavailable,
        level: policy.level,
        forbid: policy.forbid_imports.clone(),
        new_imports: Vec::new(),
        new_import_count: 0,
        exemptions: Vec::new(),
        unavailable_reason: Some(reason),
        unknown_reason: None,
        map_commit,
        commits_behind,
        files_examined: 0,
        coverage: Vec::new(),
        warnings: Vec::new(),
    }
}

pub(super) fn unknown(
    policy: &BoundaryPolicy,
    reason: String,
    map_commit: Option<String>,
    commits_behind: Option<u64>,
) -> ImportBoundaryFinding {
    ImportBoundaryFinding {
        status: ImportCheckStatus::Unknown,
        unavailable_reason: None,
        unknown_reason: Some(reason),
        ..unavailable(policy, String::new(), map_commit, commits_behind)
    }
}
