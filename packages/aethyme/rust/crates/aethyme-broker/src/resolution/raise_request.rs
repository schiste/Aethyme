//! Raising a request for a composition.

use super::*;

/// Raise a resolution request for `composition`, which `request` produced
/// in `repo`: from its conflicts, or, for a candidate, from `checks` that
/// failed on it. Anything else has nothing to resolve. `preference` is
/// authorized by whoever raises the request; it cannot be added later.
pub fn request_resolution(
    store: &mut CollaborationStore,
    repo: &Path,
    request: &CompositionRequest,
    composition: &Composition,
    checks: &[FailedCheck],
    requirements: &[RequirementRef],
    preference: Option<Preference>,
) -> Result<ResolutionRequest, ResolutionError> {
    validate(store, request, composition)?;
    let ordered = members_of(store, request, &composition.order)?;
    let mut changed = Vec::with_capacity(ordered.len());
    for member in &ordered {
        changed.push(changed_paths(store, member)?);
    }
    let baseline = composer::retain_commit(store, repo, &request.baseline)?;
    let (trigger, decision_members, members, contents, accumulator) = match &composition.outcome {
        CompositionOutcome::Conflict { conflicts, .. } => {
            if !checks.is_empty() {
                return Err(invalid("a conflict has no candidate for checks to fail on"));
            }
            let Some(first) = conflicts.first() else {
                return Err(invalid("a conflict outcome with no conflicts"));
            };
            let Some(step) = ordered
                .iter()
                .position(|member| member.result_commit == first.input)
            else {
                return Err(invalid(format!(
                    "conflicting input {} is not in the composition order",
                    first.input.as_str()
                )));
            };
            let paths: BTreeSet<&str> = conflicts.iter().map(|c| c.path.as_str()).collect();
            let touches = |index: usize| changed[index].iter().any(|p| paths.contains(p.as_str()));
            // The decision: every selected contribution touching a
            // conflicting path, applied yet or not.
            let decision_members: Vec<GroupMember> = (0..ordered.len())
                .filter(|&index| touches(index))
                .map(|index| ordered[index].clone())
                .collect();
            // The resolver decides between those applied so far.
            let members: Vec<GroupMember> = (0..=step)
                .filter(|&index| index == step || touches(index))
                .map(|index| ordered[index].clone())
                .collect();
            let contents = ordered[..step].to_vec();
            let accumulator = accumulator_before(store, repo, request, &composition.order, step)?
                .unwrap_or_else(|| baseline.clone());
            let trigger = Trigger::Conflict(
                conflicts
                    .iter()
                    .map(|c| ConflictPath {
                        path: c.path.clone(),
                        input: c.input.clone(),
                        reason: c.reason.code().to_string(),
                    })
                    .collect(),
            );
            (trigger, decision_members, members, contents, accumulator)
        }
        CompositionOutcome::Candidate(candidate) => {
            if checks.is_empty() {
                return Err(invalid(
                    "a candidate with no failed checks has nothing to resolve",
                ));
            }
            // Without a qualified analysis nothing narrows the interaction,
            // so the decision is every contribution in the candidate.
            let accumulator = retained_candidate(store, candidate)?;
            let trigger = Trigger::FailedChecks {
                candidate: candidate.subject.clone(),
                checks: checks.to_vec(),
            };
            (
                trigger,
                ordered.clone(),
                ordered.clone(),
                ordered.clone(),
                accumulator,
            )
        }
        other => {
            return Err(invalid(format!(
                "a {} outcome has nothing to resolve",
                other.code()
            )));
        }
    };
    let mut requirements = requirements.to_vec();
    for requirement in &mut requirements {
        if let Some(path) = &requirement.path {
            requirement.path = Some(normalize_path(path)?);
        }
    }
    let assembled = assemble(
        store,
        Parts {
            decision_members,
            members,
            contents,
            trigger,
            baseline,
            accumulator,
            requirements,
            preference,
        },
    )?;
    let record = store_record(store, &RESOLUTION_REQUEST_SCHEMA, assembled.fields())?;
    Ok(ResolutionRequest {
        record: Some(record),
        ..assembled
    })
}

pub(super) struct Parts {
    pub(super) decision_members: Vec<GroupMember>,
    pub(super) members: Vec<GroupMember>,
    pub(super) contents: Vec<GroupMember>,
    pub(super) trigger: Trigger,
    pub(super) baseline: RetainedSnapshot,
    pub(super) accumulator: RetainedSnapshot,
    pub(super) requirements: Vec<RequirementRef>,
    pub(super) preference: Option<Preference>,
}

/// Everything derived from a request's parts: the decision, scope,
/// protection and allowance. The same code runs when a request is raised
/// and when [`resolve`] reloads it, so a record cannot claim more.
pub(super) fn assemble(
    store: &CollaborationStore,
    parts: Parts,
) -> Result<ResolutionRequest, ResolutionError> {
    let decision_paths: BTreeSet<String> = match &parts.trigger {
        Trigger::Conflict(conflicts) => conflicts.iter().map(|c| c.path.clone()).collect(),
        Trigger::FailedChecks { .. } => BTreeSet::new(),
    };
    let decision = Decision {
        kind: parts.trigger.kind(),
        members: parts
            .decision_members
            .iter()
            .map(GroupMember::pair)
            .collect(),
        paths: decision_paths,
    };
    let mut scope = BTreeSet::new();
    for member in &parts.members {
        scope.extend(changed_paths(store, member)?);
    }
    let baseline_entries = composer::snapshot_entries(store, &parts.baseline.snapshot_id)?;
    let protection = Protection::of(store, &baseline_entries, &parts.requirements)?;
    let allowance = Allowance {
        limit: MAX_SYNTHESIS_ATTEMPTS,
        used: attempts_used(store, &decision)?,
    };
    Ok(ResolutionRequest {
        record: None,
        decision,
        decision_members: parts.decision_members,
        members: parts.members,
        contents: parts.contents,
        trigger: parts.trigger,
        baseline: parts.baseline,
        accumulator: parts.accumulator,
        requirements: parts.requirements,
        scope: scope.into_iter().collect(),
        protection,
        preference: parts.preference,
        allowance,
    })
}

impl ResolutionRequest {
    fn fields(&self) -> Vec<(&'static str, Value)> {
        let members = |list: &[GroupMember]| Value::Array(list.iter().map(member_value).collect());
        let strings = |list: &mut dyn Iterator<Item = &String>| {
            Value::Array(list.map(|item| text(item)).collect())
        };
        let trigger = match &self.trigger {
            Trigger::Conflict(conflicts) => object(vec![
                ("kind", text("conflict")),
                (
                    "conflicts",
                    Value::Array(
                        conflicts
                            .iter()
                            .map(|c| {
                                object(vec![
                                    ("path", text(&c.path)),
                                    ("reason", text(&c.reason)),
                                    ("input", text(c.input.as_str())),
                                ])
                            })
                            .collect(),
                    ),
                ),
            ]),
            Trigger::FailedChecks { candidate, checks } => object(vec![
                ("kind", text("failed_checks")),
                ("candidate", text(candidate.as_str())),
                (
                    "checks",
                    Value::Array(checks.iter().map(|c| text(&c.check)).collect()),
                ),
            ]),
        };
        let mut fields = vec![
            ("schema", text(RESOLUTION_REQUEST_SCHEMA_NAME)),
            ("kind", text(self.decision.kind)),
            ("decision", text(&self.decision.key())),
            ("decision_members", members(&self.decision_members)),
            ("decision_paths", strings(&mut self.decision.paths.iter())),
            ("members", members(&self.members)),
            ("contents", members(&self.contents)),
            ("trigger", trigger),
            ("baseline", text(self.baseline.snapshot_id.as_str())),
            ("baseline_commit", text(self.baseline.commit.as_str())),
            ("accumulator", text(self.accumulator.snapshot_id.as_str())),
            ("accumulator_commit", text(self.accumulator.commit.as_str())),
            (
                "requirements",
                Value::Array(
                    self.requirements
                        .iter()
                        .map(|r| {
                            let mut m = vec![("id", text(&r.id))];
                            if let Some(path) = &r.path {
                                m.push(("path", text(path)));
                            }
                            object(m)
                        })
                        .collect(),
                ),
            ),
            ("scope", strings(&mut self.scope.iter())),
            (
                "protected",
                Value::Array(self.protection.describe().iter().map(|p| text(p)).collect()),
            ),
        ];
        if let Some(preference) = &self.preference {
            fields.push((
                "preference",
                object(vec![
                    ("authorized_by", text(&preference.authorized_by)),
                    ("prefer", text(&preference.prefer)),
                ]),
            ));
        }
        fields
    }
}
