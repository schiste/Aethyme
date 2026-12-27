//! Turning a request into an ordered plan.

use super::*;

pub(super) fn plan(
    store: &CollaborationStore,
    request: &CompositionRequest,
    known: &Baseline,
    deliveries: &[String],
    usage: &mut BudgetUsage,
) -> Result<Result<Plan, Refused>, ComposeError> {
    let catalog = catalog(request)?;

    // Deliveries in policy order. Every delivered name is checked against
    // its own requirements and group below; a repeat by name, or by
    // lineage under another name, then applies once.
    let mut delivered: Vec<&ContributionSpec> = Vec::new();
    for id in deliveries {
        let Some(spec) = catalog.get(id.as_str()) else {
            return Ok(Err(refused(
                Refusal::MissingInput,
                format!("{id} is not a known contribution"),
            )));
        };
        if !delivered.iter().any(|known| known.id == spec.id) {
            delivered.push(spec);
        }
    }
    let mut selected: Vec<&ContributionSpec> = Vec::new();
    // Each delivered name to the index of the contribution it applies as.
    let mut applies_as: BTreeMap<&str, usize> = BTreeMap::new();
    for spec in &delivered {
        let index = match selected
            .iter()
            .position(|known| known.lineage.is_some() && known.lineage == spec.lineage)
        {
            Some(index) => index,
            None => {
                selected.push(spec);
                selected.len() - 1
            }
        };
        applies_as.insert(&spec.id, index);
    }
    usage.contributions = selected.len();
    if selected.len() > request.budget.max_contributions {
        return Ok(Err(refused(
            Refusal::BudgetExhausted,
            format!(
                "{} contributions selected, over the budget of {}",
                selected.len(),
                request.budget.max_contributions
            ),
        )));
    }
    let is_selected = |id: &str| applies_as.contains_key(id);

    // Revisions of one contribution share a line, named by its first
    // revision, or, when `revision_of` loops, by the loop's least name.
    let line = |id: &str| -> String {
        let mut chain: Vec<&str> = vec![id];
        while let Some(previous) = catalog
            .get(chain[chain.len() - 1])
            .and_then(|spec| spec.revision_of.as_deref())
        {
            if let Some(start) = chain.iter().position(|seen| *seen == previous) {
                return chain[start..].iter().min().expect("non-empty").to_string();
            }
            chain.push(previous);
        }
        chain[chain.len() - 1].to_string()
    };
    let mut lines: BTreeMap<String, &str> = BTreeMap::new();
    for spec in &delivered {
        if let Some(other) = lines.insert(line(&spec.id), &spec.id) {
            return Ok(Err(refused(
                Refusal::CompetingRevisions,
                format!("{other} and {} are revisions of one contribution", spec.id),
            )));
        }
    }
    for spec in &delivered {
        for constituent in &spec.derived_from {
            if let Some(other) = lines.get(&line(constituent)) {
                return Ok(Err(refused(
                    Refusal::CompetingRevisions,
                    format!(
                        "{} was synthesized from {constituent}; {other} cannot be applied again",
                        spec.id
                    ),
                )));
            }
        }
    }
    for spec in &delivered {
        for required in &spec.requires {
            if is_selected(required) {
                continue;
            }
            if let Some(other) = lines.get(&line(required)) {
                return Ok(Err(refused(
                    Refusal::CompetingRevisions,
                    format!(
                        "{} requires {required}, but the selection has the revision {other}",
                        spec.id
                    ),
                )));
            }
            return Ok(Err(refused(
                Refusal::MissingInput,
                format!("{} requires {required}, which is not selected", spec.id),
            )));
        }
    }
    let groups: BTreeSet<&str> = delivered
        .iter()
        .filter_map(|spec| spec.atomic_group.as_deref())
        .collect();
    for group in groups {
        for member in request
            .catalog
            .iter()
            .filter(|spec| spec.atomic_group.as_deref() == Some(group))
        {
            if !lines.contains_key(&line(&member.id)) {
                return Ok(Err(refused(
                    Refusal::MissingInput,
                    format!("atomic group {group} also needs {}", member.id),
                )));
            }
        }
    }

    // Retrieve. Lineage is read from the archive, not trusted from the
    // caller.
    let baseline = known.retained.clone();
    let mut retained = Vec::with_capacity(selected.len());
    for spec in &selected {
        let Some(contribution) = retained_of(store, spec)? else {
            return Ok(Err(refused(
                Refusal::MissingInput,
                format!("{} is not retained", spec.id),
            )));
        };
        retained.push(contribution);
    }

    // Lineage: each base is the baseline or exactly a selected result.
    let mut edges: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); selected.len()];
    for (index, contribution) in retained.iter().enumerate() {
        let base = &contribution.base.snapshot_id;
        if *base == baseline.snapshot_id || known.accepted.contains(base) {
            continue;
        }
        if let Some(parent) = retained
            .iter()
            .enumerate()
            .find(|(other, candidate)| *other != index && candidate.result.snapshot_id == *base)
            .map(|(other, _)| other)
        {
            edges[index].insert(parent);
            continue;
        }
        for spec in &request.catalog {
            if is_selected(&spec.id) {
                continue;
            }
            if let Some(known) = retained_of(store, spec)?
                && known.result.snapshot_id == *base
            {
                return Ok(Err(refused(
                    Refusal::MissingInput,
                    format!(
                        "{} was built on the result of {}, which is not selected",
                        selected[index].id, spec.id
                    ),
                )));
            }
        }
        return Ok(Err(refused(
            Refusal::UnknownBase,
            format!(
                "{} starts from {base}, which is neither accepted history nor a known result",
                selected[index].id
            ),
        )));
    }
    for spec in &delivered {
        let index = applies_as[spec.id.as_str()];
        for required in &spec.requires {
            // A literal self requirement is a cycle. A different delivered
            // alias of the same retained input still satisfies a prerequisite
            // without applying that input again.
            if let Some(&parent) = applies_as.get(required.as_str())
                && (parent != index || required == &spec.id)
            {
                edges[index].insert(parent);
            }
        }
    }

    // Admission groups include dependency closure and atomic replacements.
    // Grouping is conservative: coupled work receives service together.
    let mut roots: Vec<usize> = (0..selected.len()).collect();
    fn root(roots: &[usize], mut index: usize) -> usize {
        while roots[index] != index {
            index = roots[index];
        }
        index
    }
    fn join(roots: &mut [usize], a: usize, b: usize) {
        let a = root(roots, a);
        let b = root(roots, b);
        roots[b] = a;
    }
    for (child, parents) in edges.iter().enumerate() {
        for &parent in parents {
            join(&mut roots, child, parent);
        }
    }
    let mut atomic: BTreeMap<&str, usize> = BTreeMap::new();
    for member in &request.catalog {
        if let Some(group) = member.atomic_group.as_deref()
            && let Some(delivered) = lines.get(&line(&member.id))
            && let Some(&index) = applies_as.get(delivered)
        {
            if let Some(&other) = atomic.get(group) {
                join(&mut roots, other, index);
            } else {
                atomic.insert(group, index);
            }
        }
    }

    // Topological order; ties keep the order of first delivery.
    let mut placed = vec![false; selected.len()];
    let mut steps = Vec::with_capacity(selected.len());
    while steps.len() < selected.len() {
        let Some(next) = (0..selected.len())
            .find(|&index| !placed[index] && edges[index].iter().all(|&parent| placed[parent]))
        else {
            let stuck: Vec<&str> = (0..selected.len())
                .filter(|&index| !placed[index])
                .map(|index| selected[index].id.as_str())
                .collect();
            return Ok(Err(refused(
                Refusal::DependencyCycle,
                format!("{} depend on each other", stuck.join(", ")),
            )));
        };
        placed[next] = true;
        steps.push(next);
    }
    let mut coupled: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for &index in &steps {
        coupled
            .entry(root(&roots, index))
            .or_default()
            .push(selected[index].id.clone());
    }
    let mut retained: Vec<Option<RetainedContribution>> = retained.into_iter().map(Some).collect();
    let steps = steps
        .into_iter()
        .map(|index| Planned {
            spec: selected[index].clone(),
            retained: retained[index].take().expect("each index placed once"),
        })
        .collect();
    Ok(Ok(Plan {
        baseline,
        steps,
        coupled: coupled.into_values().collect(),
    }))
}
