//! Judging one decision source.

use super::*;

impl Verdict {
    pub(super) fn passes(&self) -> bool {
        matches!(
            self,
            Verdict::Declared { .. } | Verdict::JustifiedNone { .. }
        )
    }
}

/// Judge the readable sources together: the most restrictive decision any of
/// them declares wins, exactly as it did when they were one text.
pub fn judge(sources: &[DecisionSource]) -> Verdict {
    let readable: Vec<(&str, &str)> = sources
        .iter()
        .filter_map(|source| {
            source
                .text
                .as_deref()
                .ok()
                .map(|text| (source.label.as_str(), text))
        })
        .collect();
    let combined = readable
        .iter()
        .map(|(_, text)| *text)
        .collect::<Vec<_>>()
        .join("\n");
    let Some(decision) = parse_contract_decision(&combined) else {
        return Verdict::Undeclared;
    };
    let source = readable
        .iter()
        .find(|(_, text)| parse_contract_decision(text) == Some(decision))
        .map(|(label, _)| (*label).to_string())
        .unwrap_or_default();
    if decision != Decision::None {
        return Verdict::Declared { decision, source };
    }
    match parse_contract_justification(&combined) {
        Some(justification) => Verdict::JustifiedNone {
            source,
            justification,
        },
        None => Verdict::UnjustifiedNone,
    }
}
