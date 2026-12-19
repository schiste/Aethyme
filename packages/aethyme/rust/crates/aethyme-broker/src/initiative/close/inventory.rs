use super::*;
use aethyme_graph_schema::knowledge::profiles::{Editorial, Profile};
use aethyme_graph_storage::knowledge::Snapshot;

fn transient(value: &str, item: &Initiative) -> bool {
    let normalized = value.to_lowercase().replace('\\', "/");
    [
        "scratch:",
        "/tmp/",
        "session-scratch",
        "/scratch/",
        "file://",
        "initiative:",
    ]
    .iter()
    .any(|needle| normalized.contains(*needle))
        || item
            .artifacts
            .iter()
            .any(|a| a.retention == Retention::Transient && normalized.contains(&a.sha256))
}

pub(super) fn collect(
    before: &Snapshot,
    after: &Snapshot,
    item: &Initiative,
) -> Result<BTreeMap<String, Finding>, BrokerOpError> {
    let mut findings = BTreeMap::new();
    for (id, entry) in &after.entries {
        if transient(&serde_json::to_string(entry).map_err(blocked)?, item) {
            return Err(blocked("canonical dependency on temporary storage"));
        }
        if before.entries.get(id) == Some(entry) {
            continue;
        }
        let Some(resource) = &entry.resource else {
            continue;
        };
        if resource.lifecycle.visibility > item.visibility {
            return Err(blocked("restricted lineage"));
        }
        let mut categories = vec![];
        if resource.authoritative() {
            categories.push("spec".to_owned());
        }
        if !resource.provenance.rejected_alternatives.is_empty() {
            categories.push("failed_approach".into());
        }
        for p in &resource.profiles {
            let name = match p {
                Profile::Decision(_) => "decision",
                Profile::Principle(_) | Profile::Contract(_) => "invariant",
                Profile::Lesson(_) => "lesson",
                Profile::Evaluation(_) | Profile::Metric(_) => "benchmark",
                Profile::Proposal(text) if text.starts_with("skill:") => {
                    if !matches!(
                        resource.lifecycle.editorial,
                        Editorial::Draft | Editorial::InReview
                    ) {
                        return Err(blocked("skill suggestion must enter review"));
                    }
                    "skill_review"
                }
                _ => continue,
            };
            categories.push(name.to_owned());
        }
        categories.sort();
        categories.dedup();
        if categories.is_empty() {
            continue;
        }
        if !before.entries.contains_key(id)
            && before
                .entries
                .values()
                .filter_map(|e| e.resource.as_ref())
                .any(|r| {
                    r.provenance.source == resource.provenance.source
                        && r.profiles == resource.profiles
                        && r.editions == resource.editions
                })
        {
            return Err(blocked("amend existing record first"));
        }
        findings.insert(
            id.clone(),
            Finding {
                revision: resource.revision.clone(),
                source: resource.provenance.source.clone(),
                source_revision: resource.provenance.source_revision.clone(),
                categories,
                consolidated: before.entries.contains_key(id),
            },
        );
    }
    Ok(findings)
}

pub(super) fn complete(
    old: &Initiative,
    expected: u64,
    abandon: bool,
    head: String,
    rationale: Option<String>,
) -> Result<Initiative, BrokerOpError> {
    let mut next = old.clone();
    if abandon && old.status == Status::Active {
        next.closure = Some(Closure {
            queue_id: None,
            head: head.clone(),
            candidate: None,
            findings: BTreeMap::new(),
            rationale: None,
        });
    }
    let proof = next
        .closure
        .as_mut()
        .ok_or_else(|| blocked("submit first"))?;
    if proof.head != head
        || proof.queue_id.is_none() != abandon
        || proof.findings.is_empty() != rationale.is_some()
        || rationale
            .as_ref()
            .is_some_and(|s| s.trim().is_empty() || transient(s, old))
    {
        return Err(blocked("stale head or missing justification"));
    }
    proof.rationale = rationale;
    if old.status == Status::Distilled && next == *old {
        return Ok(next);
    }
    if old.revision != expected
        || !(old.status == Status::Closing || (abandon && old.status == Status::Active))
    {
        return Err(blocked("stale closure"));
    }
    next.status = Status::Distilled;
    next.revision = expected
        .checked_add(1)
        .ok_or_else(|| blocked("revision overflow"))?;
    Ok(next)
}
