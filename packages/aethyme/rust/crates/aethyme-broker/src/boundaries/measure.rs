//! Measuring a change against the boundaries.

use super::*;

/// Measure a change against the boundaries.
///
/// `paths` are every path the change touches that counts (a rename's source
/// and destination both, already filtered of excluded files). `complete` is
/// whether that is the whole change.
pub fn measure(
    policy: &BoundaryPolicy,
    paths: &[String],
    complete: bool,
    evidence: &BoundaryEvidence,
) -> BoundaryFinding {
    let _span = crate::phase_telemetry::span("review_boundary_classify");
    let mut examples: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut neutral = 0u64;
    let unique: BTreeSet<&String> = paths.iter().collect();
    for path in unique {
        let groups = policy.groups_for(path);
        if groups.is_empty() {
            neutral += 1;
            continue;
        }
        for group in groups {
            let entry = examples.entry(group.to_string()).or_default();
            if entry.len() < BOUNDARY_EXAMPLES_PER_GROUP {
                entry.push(path.clone());
            }
        }
    }
    let touched: BTreeSet<String> = examples.keys().cloned().collect();
    let groups_touched: Vec<String> = touched.iter().cloned().collect();
    let (status, allowed_by, reason) = if !complete {
        (
            BoundaryStatus::Unknown,
            None,
            "the provider's file list is shorter than the change, so some paths were not seen"
                .to_string(),
        )
    } else if policy.allows(&touched) {
        let allowed_by = (touched.len() > 1)
            .then(|| policy.allowed_by(&touched))
            .flatten();
        (
            BoundaryStatus::Allowed,
            allowed_by,
            if touched.is_empty() {
                "no counted path belongs to a group".to_string()
            } else if touched.len() == 1 {
                format!("only the {} group is touched", groups_touched[0])
            } else {
                format!("{} are allowed together", groups_touched.join(", "))
            },
        )
    } else {
        (
            BoundaryStatus::Crossed,
            None,
            format!(
                "{} are touched and no `allow` set covers them",
                groups_touched.join(", ")
            ),
        )
    };
    let exemptions = if status == BoundaryStatus::Crossed {
        policy.exemptions(evidence)
    } else {
        Vec::new()
    };
    BoundaryFinding {
        status,
        level: policy.level,
        groups_touched,
        examples,
        neutral_paths: neutral,
        allowed_by,
        exemptions,
        reason,
    }
}
