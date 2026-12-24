//! What a finding requires and says.

use super::*;

impl BoundaryFinding {
    /// Whether the change crossed and nothing exempts it.
    pub fn is_unexempted_crossing(&self) -> bool {
        self.status == BoundaryStatus::Crossed && self.exemptions.is_empty()
    }

    /// Whether `error` mode must refuse: an unexempted crossing, or a change
    /// that could not be measured. Mirrors `pr_size`, which also refuses what
    /// it cannot measure.
    pub fn refuses_in_error_mode(&self) -> bool {
        self.level == BoundaryLevel::Error
            && (self.is_unexempted_crossing() || self.status == BoundaryStatus::Unknown)
    }

    /// Whether the finding is worth showing at all.
    pub fn is_reportable(&self) -> bool {
        self.level != BoundaryLevel::Off && self.status != BoundaryStatus::Allowed
    }

    /// One line for the owned comment and the push output.
    pub fn summary_line(&self) -> String {
        match self.status {
            BoundaryStatus::Allowed => {
                format!("Boundary **allowed** ({})", self.groups_label())
            }
            BoundaryStatus::Unknown => {
                format!("Boundary **not determined** — {}", inert(&self.reason))
            }
            BoundaryStatus::Crossed => {
                let mut line = format!("Boundary **crossed**: {}", self.groups_label());
                let examples: Vec<String> = self
                    .examples
                    .iter()
                    .filter_map(|(group, paths)| {
                        paths
                            .first()
                            .map(|path| format!("{group}: `{}`", inert(path)))
                    })
                    .collect();
                if !examples.is_empty() {
                    line.push_str(&format!(" (e.g. {})", examples.join(", ")));
                }
                for exemption in &self.exemptions {
                    line.push_str(&format!(
                        " — exempt by {} `{}`",
                        exemption.source,
                        inert(&exemption.detail)
                    ));
                }
                line
            }
        }
    }
}
