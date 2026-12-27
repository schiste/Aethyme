//! What a finding says.

use super::*;

impl FileRuleReport {
    fn describe(finding: &FileRuleFinding) -> String {
        let unit = match finding.rule {
            FileRule::Functions => "functions",
            FileRule::Lines => "code lines",
        };
        let counts = match finding.base {
            None => format!("new file, {} {unit}", finding.head),
            Some(base) => format!("{base} -> {} {unit}", finding.head),
        };
        let renamed = finding
            .old_path
            .as_deref()
            .map_or(String::new(), |old| format!(" (renamed from {old})"));
        format!(
            "{}{renamed}: {counts} (limit {})",
            finding.path, finding.limit
        )
    }

    /// Why the change is refused, naming every blocking file.
    pub fn refusal_message(&self) -> String {
        let blocking: Vec<&FileRuleFinding> = self
            .findings
            .iter()
            .filter(|finding| finding.severity == FileRuleLevel::Error)
            .collect();
        let mut message = format!(
            "{} code file(s) exceed the {FILE_RULES_TABLE} limits (max_functions = {}, \
             max_lines = {}), and each is new in this change or grew:",
            blocking.len(),
            self.max_functions,
            self.max_lines
        );
        for finding in blocking {
            message.push_str("\n  - ");
            message.push_str(&Self::describe(finding));
        }
        message.push_str(&format!(
            "\nSplit each file into modules of at most {} functions; a file that was already \
             over the limit only needs to not grow. Functions are top-level functions, \
             function-valued top-level variables and top-level class methods. Configure under \
             {FILE_RULES_TABLE} in .aethyme/config.toml.",
            self.max_functions
        ));
        message
    }

    /// One human line per warning, without a leading `Warning:`.
    pub fn warning_lines(&self) -> Vec<String> {
        let findings = self
            .findings
            .iter()
            .filter(|finding| finding.severity == FileRuleLevel::Warning)
            .map(|finding| match (finding.rule, finding.partial) {
                (FileRule::Functions, true) => format!(
                    "{} could not be fully parsed; function count may be low ({} counted, \
                     limit {}). {FILE_RULES_TABLE} did not block it.",
                    finding.path, finding.head, finding.limit
                ),
                (FileRule::Functions, false) => format!(
                    "{}; split it into modules of at most {} functions ({FILE_RULES_TABLE}).",
                    Self::describe(finding),
                    finding.limit
                ),
                (FileRule::Lines, _) => format!(
                    "{} has {} code lines, over {FILE_RULES_TABLE} max_lines = {}; it may be \
                     too long, consider splitting it.",
                    finding.path, finding.head, finding.limit
                ),
            });
        self.notices.iter().cloned().chain(findings).collect()
    }

    /// A report for a change that could not be measured: nothing enforced.
    pub fn unmeasured(policy: &FileRulesPolicy, head: &str, reason: &str) -> Self {
        Self {
            max_functions: policy.max_functions,
            functions_level: policy.functions_level,
            max_lines: policy.max_lines,
            lines_level: policy.lines_level,
            configured: policy.configured,
            base: String::new(),
            head: head.to_string(),
            files_checked: 0,
            files_skipped: 0,
            files_partial: 0,
            blocked: false,
            measured: false,
            findings: Vec::new(),
            notices: vec![format!(
                "could not measure {FILE_RULES_TABLE} ({reason}); not enforced for this change."
            )],
        }
    }
}
