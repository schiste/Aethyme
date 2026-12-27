//! The lines a finding is reported with.

use super::*;

impl ImportBoundaryFinding {
    pub fn summary_line(&self) -> String {
        let mut line = self.status_line();
        for warning in &self.warnings {
            line.push_str(&format!(" Warning: {}.", printable(warning)));
        }
        line
    }

    /// One line per language the map read: files scanned, imports, and how
    /// many of them resolved to no file of the repository.
    pub fn coverage_lines(&self) -> Vec<String> {
        coverage_lines(&self.coverage)
    }

    fn status_line(&self) -> String {
        match self.status {
            ImportCheckStatus::Clean => "No forbidden import is added.".to_string(),
            ImportCheckStatus::Unavailable => format!(
                "Forbidden imports were not checked: {}.",
                printable(self.unavailable_reason.as_deref().unwrap_or("unavailable"))
            ),
            ImportCheckStatus::Unknown => format!(
                "Forbidden imports could not be checked because of this change: {}.{}",
                printable(self.unknown_reason.as_deref().unwrap_or("unknown")),
                self.exemption_suffix()
            ),
            ImportCheckStatus::Violations => {
                let mut line = format!("{} forbidden import(s) added", self.new_import_count);
                if let Some(first) = self.new_imports.first() {
                    line.push_str(&format!(
                        " (e.g. `{}` imports `{}`: {} must not import {})",
                        printable(&first.from),
                        printable(&first.to),
                        printable(&first.from_group),
                        printable(&first.to_group)
                    ));
                }
                line.push_str(&self.exemption_suffix());
                line
            }
        }
    }

    fn exemption_suffix(&self) -> String {
        self.exemptions
            .iter()
            .map(|exemption| {
                format!(
                    " - exempt by {} `{}`",
                    printable(&exemption.source),
                    printable(&exemption.detail)
                )
            })
            .collect()
    }
}
