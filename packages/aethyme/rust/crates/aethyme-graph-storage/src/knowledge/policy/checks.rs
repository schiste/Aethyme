use super::*;

fn compatible(from: Kind, relation: Relation, to: Kind) -> bool {
    match relation {
        Relation::Supersedes => from == to,
        Relation::Broader => from == Kind::Concept && to == Kind::Concept,
        Relation::Verifies => {
            matches!(from, Kind::Test | Kind::Evidence)
                && matches!(to, Kind::Requirement | Kind::Capability | Kind::Component)
        }
        Relation::Implements => {
            matches!(from, Kind::Component | Kind::Symbol)
                && matches!(to, Kind::Requirement | Kind::Capability)
        }
        Relation::Supports => from == Kind::Evidence,
        Relation::Contains if to == Kind::Section => matches!(from, Kind::Document | Kind::Section),
        _ => true,
    }
}

impl Report {
    pub(super) fn check_entry(
        &mut self,
        base: &Snapshot,
        candidate: &Snapshot,
        entry: &Entry,
        ctx: &Context,
    ) {
        let id = &entry.node.id;
        let compatible = entry.links.iter().all(|edge| {
            candidate
                .entries
                .get(&edge.to)
                .is_some_and(|target| compatible(entry.node.kind, edge.relation, target.node.kind))
        });
        if !compatible {
            self.add(
                Rule::Compatibility,
                id,
                Verdict::Fail,
                "invalid typed relation",
            )
        }
        let previous = base.entries.get(id);
        if matches!(entry.node.kind, Kind::Requirement | Kind::Decision) && entry.resource.is_none()
        {
            self.add(
                Rule::Coverage,
                id,
                Verdict::Fail,
                "missing required product record",
            );
        }
        if let Some(record) = &entry.resource {
            let before = previous.and_then(|e| e.resource.as_ref());
            let protected = record.lifecycle.authority == Authority::Normative
                || record.lifecycle.editorial == Editorial::Approved
                || before.is_some_and(|r| {
                    r.lifecycle.authority == Authority::Normative
                        || r.lifecycle.editorial == Editorial::Approved
                });
            if protected && previous != Some(entry) && !ctx.approved(id) {
                self.review_required.insert(id.clone());
                self.add(
                    Rule::Transition,
                    id,
                    Verdict::Fail,
                    "protected change needs human review",
                );
            }
            if matches!(
                record.lifecycle.implementation,
                Implementation::Shipped | Implementation::Partial
            ) {
                let current = record
                    .evidence
                    .iter()
                    .filter(|e| e.resource_revision == record.revision)
                    .collect::<Vec<_>>();
                let verdict = if current.is_empty() || current.iter().any(|e| !e.passed) {
                    Verdict::Fail
                } else if current.iter().all(|e| {
                    ctx.verified.contains(&(
                        ctx.subject.clone(),
                        id.clone(),
                        e.evidence_id.clone(),
                        e.implementation_revision.clone(),
                    ))
                }) {
                    Verdict::Pass
                } else {
                    Verdict::Unknown
                };
                self.add(
                    Rule::Evidence,
                    id,
                    verdict,
                    "current external evidence required",
                );
            } else {
                self.add(
                    Rule::Evidence,
                    id,
                    Verdict::NotApplicable,
                    "no delivery claim",
                );
            }
        }
    }
}
