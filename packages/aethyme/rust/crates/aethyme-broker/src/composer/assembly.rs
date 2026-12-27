//! Applying a plan to the baseline.

use super::*;

pub(super) fn build(
    inputs: BuildInputs<'_>,
    progress: (&mut BudgetUsage, &mut Vec<String>),
    profile: &mut MergeProfile<'_>,
) -> Result<Result<Built, Refused>, ComposeError> {
    let BuildInputs {
        store,
        repo,
        request,
        baseline,
        deliveries,
        seeded_conflict,
    } = inputs;
    let (usage, order) = progress;
    let plan = match plan(store, request, baseline, deliveries, usage)? {
        Ok(plan) => plan,
        Err(refusal) => return Ok(Err(refusal)),
    };
    order.extend(plan.steps.iter().map(|step| step.spec.id.clone()));
    if let Some(seed) = seeded_conflict
        && let Err(refusal) = validate_seeded_plan(request, &plan, seed)
    {
        return Ok(Err(refusal));
    }

    let mut reader = Reader {
        store,
        cache: HashMap::new(),
        cached_bytes: 0,
        charged: HashSet::new(),
        manifests: HashMap::new(),
        bytes: 0,
    };
    let baseline_entries = reader.entries(&plan.baseline.snapshot_id)?;
    if let Err(refusal) = reader.within(usage, request) {
        return Ok(Err(refusal));
    }
    let mut accumulator = if let Some(seed) = seeded_conflict {
        reader.entries(&seed.synthesis.candidate.subject)?
    } else {
        baseline_entries.clone()
    };
    if let Some(seed) = seeded_conflict {
        for step in plan.steps.iter().take(seed.prefix_len) {
            let base = reader.entries(&step.retained.base.snapshot_id)?;
            let result = reader.entries(&step.retained.result.snapshot_id)?;
            usage.paths += base
                .keys()
                .chain(result.keys())
                .filter(|path| base.get(*path) != result.get(*path))
                .collect::<BTreeSet<_>>()
                .len();
            if usage.paths > request.budget.max_paths {
                return Ok(Err(refused(
                    Refusal::BudgetExhausted,
                    format!(
                        "seed prefix reads {} changed paths, over the budget of {} in all",
                        usage.paths, request.budget.max_paths
                    ),
                )));
            }
            if let Err(refusal) = reader.within(usage, request) {
                return Ok(Err(refusal));
            }
        }
    }
    let scratch = tempfile::tempdir().map_err(|source| io(Path::new("<tempdir>"), source))?;
    for (index, step) in plan.steps.iter().enumerate() {
        if seeded_conflict.is_some_and(|seed| index < seed.prefix_len) {
            continue;
        }
        if profile
            .accepted_baseline
            .as_ref()
            .is_some_and(|accepted| accepted.lineages.contains(&step.retained.lineage_record_id))
        {
            continue;
        }
        let base = reader.entries(&step.retained.base.snapshot_id)?;
        let result = reader.entries(&step.retained.result.snapshot_id)?;
        if let Err(refusal) = reader.within(usage, request) {
            return Ok(Err(refusal));
        }
        let paths: BTreeSet<&Vec<u8>> = base
            .keys()
            .chain(result.keys())
            .filter(|path| base.get(*path) != result.get(*path))
            .collect();
        usage.paths += paths.len();
        if usage.paths > request.budget.max_paths {
            return Ok(Err(refused(
                Refusal::BudgetExhausted,
                format!(
                    "{} changes {} paths, over the budget of {} in all",
                    step.spec.id,
                    paths.len(),
                    request.budget.max_paths
                ),
            )));
        }
        let mut staged = Vec::new();
        let mut conflicts = Vec::new();
        for path in paths {
            let applied = match apply_path(
                &mut reader,
                PathMerge {
                    scratch: scratch.path(),
                    path,
                    profile,
                },
                base.get(path).copied(),
                accumulator.get(path).copied(),
                result.get(path).copied(),
                usage,
                request,
            )? {
                Ok(applied) => applied,
                Err(refusal) => return Ok(Err(refusal)),
            };
            match applied {
                Ok(entry) => {
                    // What the candidate will hold is charged before it is
                    // read or written, whether it is added, replaced or
                    // merged.
                    if let Some((_, digest)) = entry {
                        reader.charge(&digest)?;
                    }
                    staged.push((path.clone(), entry));
                }
                Err(reason) => conflicts.push(CompositionConflict {
                    path: String::from_utf8_lossy(path).into_owned(),
                    input: step.retained.result.commit.clone(),
                    reason,
                }),
            }
        }
        if let Err(refusal) = reader.within(usage, request) {
            return Ok(Err(refusal));
        }
        if conflicts.is_empty() {
            let mut next = accumulator.clone();
            for (path, entry) in &staged {
                match entry {
                    Some(entry) => next.insert(path.clone(), *entry),
                    None => next.remove(path),
                };
            }
            for (path, entry) in &staged {
                if entry.is_some() && collides(&next, path) {
                    conflicts.push(CompositionConflict {
                        path: String::from_utf8_lossy(path).into_owned(),
                        input: step.retained.result.commit.clone(),
                        reason: ConflictReason::DirectoryFile,
                    });
                }
            }
            if conflicts.is_empty() {
                accumulator = next;
                continue;
            }
        }
        return Ok(Ok(Built::Other(CompositionOutcome::Conflict {
            baseline: plan.baseline.commit.clone(),
            conflicts,
        })));
    }
    if accumulator == baseline_entries {
        return Ok(Ok(Built::Other(CompositionOutcome::NoChange {
            baseline: plan.baseline.commit.clone(),
        })));
    }

    let snapshot = SourceSnapshot::new(
        accumulator
            .iter()
            .map(|(path, (kind, digest))| {
                SourceEntry::from_content_digest(path.clone(), *kind, *digest)
            })
            .collect::<Vec<_>>(),
    )
    .map_err(|error| ComposeError::Archive(ArchiveError::InvalidSnapshot(error)))?;
    let (tree, commit) = materialize(
        &mut reader,
        repo,
        scratch.path(),
        &plan.baseline,
        &baseline_entries,
        &accumulator,
    )?;
    usage.bytes = reader.bytes;
    let observed = collaboration_archive::snapshot_of_commit(repo, &commit)?.id();
    if observed != snapshot.id() {
        return Err(ComposeError::SubjectMismatch {
            commit: commit.as_str().to_string(),
            expected: snapshot.id().to_string(),
            observed: observed.to_string(),
        });
    }
    let inputs = plan
        .steps
        .iter()
        .map(|step| CandidateInput {
            base: step.retained.base.commit.clone(),
            result: step.retained.result.commit.clone(),
            base_snapshot: Some(step.retained.base.snapshot_id.clone()),
            result_snapshot: Some(step.retained.result.snapshot_id.clone()),
        })
        .collect();
    let candidate = Candidate {
        subject: snapshot.id(),
        tree,
        commit,
        baseline: plan.baseline.commit.clone(),
        baseline_source: COMPOSER_BASELINE_SOURCE,
        inputs,
        producer: Producer::Composer {
            profile: profile.name().to_string(),
        },
        mode: if seeded_conflict.is_some() {
            CompositionMode::Hybrid
        } else {
            profile.mode()
        },
    };
    Ok(Ok(Built::Candidate(candidate, plan)))
}

/// Whether `path` is a file where `entries` also needs a directory: one of
/// its parents is a file, or another path lies beneath it.
fn collides(entries: &Entries, path: &[u8]) -> bool {
    let parent_is_file = path
        .iter()
        .enumerate()
        .filter(|(_, byte)| **byte == b'/')
        .any(|(index, _)| entries.contains_key(&path[..index]));
    let mut beneath = path.to_vec();
    beneath.push(b'/');
    let has_children = entries
        .range(beneath.clone()..)
        .next()
        .is_some_and(|(other, _)| other.starts_with(&beneath));
    parent_is_file || has_children
}
