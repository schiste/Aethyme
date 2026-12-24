//! The dependency graph of a selection.

use super::*;

pub(super) fn validate_dependency_dag(
    spec: &TargetSpec,
    selected: &[String],
) -> Result<(), TargetError> {
    let selected_ids: BTreeSet<_> = selected.iter().map(String::as_str).collect();
    if selected_ids.is_empty() || selected_ids.len() != selected.len() {
        return Err(TargetError::Invalid(
            "D10 selected dependency graph is empty or duplicated".into(),
        ));
    }
    let catalog: BTreeMap<_, _> = spec
        .contributions
        .iter()
        .map(|contribution| (contribution.id.as_str(), contribution))
        .collect();
    let mut indegree = BTreeMap::<&str, usize>::new();
    for id in &selected_ids {
        let contribution = catalog
            .get(id)
            .ok_or_else(|| TargetError::Invalid("D10 selected contribution is missing".into()))?;
        for dependency in &contribution.requires {
            if !selected_ids.contains(dependency.as_str()) {
                return Err(TargetError::Invalid(
                    "D10 dependency is not selected".into(),
                ));
            }
        }
        indegree.insert(id, contribution.requires.len());
    }
    let mut ready: Vec<_> = indegree
        .iter()
        .filter_map(|(id, degree)| (*degree == 0).then_some(*id))
        .collect();
    let mut visited = 0usize;
    while let Some(completed) = ready.pop() {
        visited += 1;
        for (id, contribution) in &catalog {
            if !selected_ids.contains(id)
                || !contribution
                    .requires
                    .iter()
                    .any(|dependency| dependency.as_str() == completed)
            {
                continue;
            }
            let degree = indegree
                .get_mut(id)
                .ok_or_else(|| TargetError::Invalid("D10 dependency graph".into()))?;
            *degree -= 1;
            if *degree == 0 {
                ready.push(id);
            }
        }
    }
    if visited != selected_ids.len() {
        return Err(TargetError::Invalid(
            "D10 dependency graph contains a cycle".into(),
        ));
    }
    Ok(())
}

pub(super) fn validate_dependencies(
    spec: &TargetSpec,
    pins: &[D10RevisionPin],
    revisions: &BTreeMap<String, ContributionRevision>,
) -> Result<(), TargetError> {
    let pins: BTreeMap<_, _> = pins
        .iter()
        .map(|pin| (pin.contribution.as_str(), pin))
        .collect();
    let contributions: BTreeMap<_, _> = spec
        .contributions
        .iter()
        .map(|contribution| (contribution.id.as_str(), contribution))
        .collect();
    for (target_id, revision) in revisions {
        let contribution = contributions
            .get(target_id.as_str())
            .ok_or_else(|| TargetError::Invalid("D10 target contribution".into()))?;
        let mut expected = contribution
            .requires
            .iter()
            .map(|dependency| {
                pins.get(dependency.as_str())
                    .ok_or_else(|| TargetError::Invalid("D10 dependency is not selected".into()))
                    .and_then(|pin| record_id(&pin.revision_record_id))
            })
            .collect::<Result<Vec<_>, _>>()?;
        expected.sort();
        if revision.depends_on() != expected {
            return Err(TargetError::Invalid(
                "D10 dependency mapping does not match target requirements".into(),
            ));
        }
    }
    Ok(())
}
