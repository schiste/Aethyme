//! Pure native checks for publication. Context comes from trusted review adapters,
//! never from the bytes being judged.
use super::*;
use aethyme_graph_schema::knowledge::{
    Relation,
    profiles::{Authority, Implementation},
};
mod checks;
#[cfg(test)]
mod tests;
mod trusted;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Pass,
    Fail,
    Unknown,
    NotApplicable,
    Error,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    Shape,
    Coverage,
    Compatibility,
    Policy,
    Transition,
    Evidence,
}

#[derive(Clone, Debug)]
pub struct Exception {
    pub rule: Rule,
    pub target: String,
    pub subject: String,
    pub reviewer: String,
    pub reason: String,
    pub expires_ms: i64,
}

/// Only populate from authenticated, externally verified records. Deliberately
/// no Deserialize: requests and authored records cannot supply approval.
#[derive(Default)]
pub struct Context {
    pub subject: String,
    pub now_ms: i64,
    pub human_authorities: BTreeSet<String>,
    pub exceptions: Vec<Exception>,
    /// (exact candidate, resource ID, trusted human)
    pub approvals: BTreeSet<(String, String, String)>,
    /// (exact candidate, resource ID, evidence ID, applicable revision)
    pub verified: BTreeSet<(String, String, String, String)>,
}

#[derive(Debug, Serialize)]
pub struct Finding {
    pub rule: Rule,
    pub target: String,
    pub verdict: Verdict,
    pub reason: &'static str,
    pub excepted: bool,
}

#[derive(Default, Debug, Serialize)]
pub struct Report {
    pub findings: Vec<Finding>,
    pub checked: usize,
    pub review_required: BTreeSet<String>,
    pub elapsed_us: u128,
}

impl Report {
    pub fn passes(&self) -> bool {
        self.checked > 0
            && self
                .findings
                .iter()
                .any(|f| f.rule == Rule::Coverage && f.verdict == Verdict::Pass)
            && self
                .findings
                .iter()
                .all(|f| matches!(f.verdict, Verdict::Pass | Verdict::NotApplicable) || f.excepted)
    }

    fn add(&mut self, rule: Rule, id: &str, verdict: Verdict, reason: &'static str) {
        self.findings.push(Finding {
            rule,
            target: id.into(),
            verdict,
            reason,
            excepted: false,
        });
    }
}

pub fn evaluate(base: &Snapshot, candidate: &Snapshot, ctx: &Context) -> Report {
    let start = std::time::Instant::now();
    let mut report = Report::default();
    if ctx.subject.trim().is_empty() || ctx.now_ms <= 0 || base.validate().is_err() {
        report.add(
            Rule::Shape,
            "base",
            Verdict::Error,
            "missing trusted context or invalid base",
        );
    } else if candidate.validate().is_err() {
        report.add(
            Rule::Shape,
            "candidate",
            Verdict::Fail,
            "invalid identity, shape, lifecycle, parent or edge",
        );
    } else if candidate.entries.is_empty() {
        report.add(
            Rule::Coverage,
            "candidate",
            Verdict::Fail,
            "empty universal match",
        );
    } else {
        report.checked = candidate.entries.len();
        report.add(Rule::Shape, "candidate", Verdict::Pass, "validated graph");
        report.add(Rule::Coverage, "candidate", Verdict::Pass, "nonempty scope");
        for (id, entry) in &candidate.entries {
            if entry.node.partial {
                report.add(Rule::Coverage, id, Verdict::Unknown, "partial input");
            }
            report.check_entry(base, candidate, entry, ctx);
        }
        report.protect(base, candidate, ctx);
        report.apply_exceptions(ctx);
    }
    report.elapsed_us = start.elapsed().as_micros();
    report
}
