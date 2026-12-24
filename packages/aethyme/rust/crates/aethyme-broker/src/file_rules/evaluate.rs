//! Judging measured files.

use super::*;

/// Judge one change. Pure: the caller measured every file.
pub fn evaluate(policy: &FileRulesPolicy, samples: &[FileSample]) -> Vec<FileRuleFinding> {
    let mut findings = Vec::new();
    for sample in samples {
        let finding = |rule, severity, base: Option<u64>, head, limit, partial| FileRuleFinding {
            path: sample.path.clone(),
            old_path: sample.old_path.clone(),
            rule,
            severity,
            base,
            head,
            limit,
            partial,
        };
        let base_partial = sample.base.is_some_and(|base| base.partial);
        // Only a file that is new or grew is reported at all: a file the
        // change touched but did not enlarge is grandfathered, warnings too.
        let functions_grew = sample
            .base
            .is_none_or(|base| sample.head.functions > base.functions);
        let lines_grew = sample
            .base
            .is_none_or(|base| sample.head.lines > base.lines);
        if policy.functions_level != FileRuleLevel::Off {
            let base = sample.base.map(|base| base.functions);
            let head = sample.head.functions;
            let violates = head > policy.max_functions && functions_grew;
            if sample.head.partial && (functions_grew || lines_grew) {
                // A count that may be low proves nothing: warn, never block.
                findings.push(finding(
                    FileRule::Functions,
                    FileRuleLevel::Warning,
                    base,
                    head,
                    policy.max_functions,
                    true,
                ));
            } else if violates && base_partial {
                findings.push(finding(
                    FileRule::Functions,
                    FileRuleLevel::Warning,
                    base,
                    head,
                    policy.max_functions,
                    true,
                ));
            } else if violates && !sample.head.partial {
                findings.push(finding(
                    FileRule::Functions,
                    policy.functions_level,
                    base,
                    head,
                    policy.max_functions,
                    false,
                ));
            }
        }
        if policy.lines_level != FileRuleLevel::Off
            && sample.head.lines > policy.max_lines
            && lines_grew
        {
            let partial = sample.head.partial || base_partial;
            let severity = if policy.lines_level == FileRuleLevel::Error && !partial {
                FileRuleLevel::Error
            } else {
                FileRuleLevel::Warning
            };
            findings.push(finding(
                FileRule::Lines,
                severity,
                sample.base.map(|base| base.lines),
                sample.head.lines,
                policy.max_lines,
                sample.head.partial,
            ));
        }
    }
    findings
}
