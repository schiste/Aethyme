//! Applying a response and checking its scope.

use super::*;

pub(super) fn apply_response(
    store: &mut CollaborationStore,
    repo: &Path,
    request: &ResolutionRequest,
    response: Result<Response, String>,
    identity: &ResolverIdentity,
    attempt: u32,
) -> Result<ResolutionOutcome, ResolutionError> {
    let proposal = match response {
        Ok(Response::Proposal(proposal)) => proposal,
        Ok(Response::Unresolved(detail)) => {
            return Ok(failed(ResolutionFailure::Unresolved, detail));
        }
        Ok(Response::Inconclusive(detail)) => {
            return Ok(failed(ResolutionFailure::Inconclusive, detail));
        }
        Err(detail) => return Ok(failed(ResolutionFailure::InfrastructureDeferred, detail)),
    };

    let accumulator = composer::snapshot_entries(store, &request.accumulator.snapshot_id)?;
    let violations = scope_violations(request, &accumulator, &proposal);
    if !violations.is_empty() {
        return Ok(failed(
            ResolutionFailure::ScopeViolation,
            violations.join("; "),
        ));
    }

    let mut entries: Entries = accumulator.clone();
    let mut blobs: HashMap<[u8; 32], Vec<u8>> = HashMap::new();
    for (path, file) in &proposal.writes {
        match file {
            Some(file) => {
                let digest: [u8; 32] = Sha256::digest(&file.bytes).into();
                blobs.insert(digest, file.bytes.clone());
                entries.insert(path.as_bytes().to_vec(), (file.kind, digest));
            }
            None => {
                entries.remove(path.as_bytes());
            }
        }
    }
    // Keeping one side, or dropping a change, is unresolved even when it
    // amounts to writing nothing at all.
    let mut contents = Contents {
        store,
        blobs: &blobs,
        manifests: HashMap::new(),
    };
    if let Some(detail) = keeps_one_side(&mut contents, request, &accumulator, &entries)? {
        return Ok(failed(ResolutionFailure::Unresolved, detail));
    }
    if let Some(detail) = drops_a_change(&mut contents, request, &accumulator, &entries)? {
        return Ok(failed(ResolutionFailure::Unresolved, detail));
    }
    if entries == accumulator {
        return Ok(failed(
            ResolutionFailure::Inconclusive,
            "the proposal changes nothing",
        ));
    }

    let (subject, tree, commit) =
        composer::materialize_candidate(store, repo, &request.baseline, &entries, blobs)?;
    // The candidate holds everything in the accumulator plus the members
    // resolved into it, and names every one.
    let mut inputs: Vec<&GroupMember> = request.contents.iter().collect();
    for member in &request.members {
        if !inputs.iter().any(|m| m.lineage == member.lineage) {
            inputs.push(member);
        }
    }
    let candidate = Candidate {
        subject,
        tree,
        commit,
        baseline: request.baseline.commit.clone(),
        baseline_source: COMPOSER_BASELINE_SOURCE,
        inputs: inputs
            .iter()
            .map(|m| CandidateInput {
                base: m.base_commit.clone(),
                result: m.result_commit.clone(),
                base_snapshot: Some(m.base.clone()),
                result_snapshot: Some(m.result.clone()),
            })
            .collect(),
        producer: Producer::Resolver {
            profile: SYNTHESIS_PROFILE.to_string(),
        },
        mode: CompositionMode::Synthesized,
    };
    let mut fields = vec![
        ("schema", text(SYNTHESIZED_GROUP_SCHEMA_NAME)),
        ("request", text(request.record().id.as_str())),
        ("decision", text(&request.decision.key())),
        (
            "constituents",
            Value::Array(request.members.iter().map(member_value).collect()),
        ),
        (
            "contents",
            Value::Array(inputs.iter().map(|m| member_value(m)).collect()),
        ),
        (
            "derived_from",
            Value::Array(inputs.iter().map(|m| text(&m.id)).collect()),
        ),
        (
            "resolver",
            object(vec![
                ("name", text(&identity.name)),
                ("version", text(&identity.version)),
            ]),
        ),
        ("attempt", Value::Integer(i64::from(attempt))),
        ("baseline", text(request.baseline.snapshot_id.as_str())),
        (
            "accumulator",
            text(request.accumulator.snapshot_id.as_str()),
        ),
        ("candidate", text(candidate.subject.as_str())),
        ("candidate_commit", text(candidate.commit.as_str())),
        ("profile", text(SYNTHESIS_PROFILE)),
        ("requires_verification", Value::Bool(true)),
    ];
    if let Some(brief) = &proposal.brief {
        fields.push(("brief", text(brief)));
    }
    let group_record = store_record(store, &SYNTHESIZED_GROUP_SCHEMA, fields)?;
    Ok(ResolutionOutcome::Synthesized(Box::new(
        SynthesizedCandidate {
            candidate,
            group_record,
        },
    )))
}

/// Every way `proposal` leaves its scope (T23).
fn scope_violations(
    request: &ResolutionRequest,
    accumulator: &Entries,
    proposal: &Proposal,
) -> Vec<String> {
    let mut violations = Vec::new();
    for (path, file) in &proposal.writes {
        if let Some(reason) = request.protection.reason(path) {
            violations.push(reason);
            continue;
        }
        if !request.scope.iter().any(|scoped| scoped == path) {
            violations.push(format!("{path} is outside the permitted paths"));
            continue;
        }
        let before = accumulator.get(path.as_bytes()).map(|(kind, _)| *kind);
        if before == Some(EntryKind::Symlink) {
            violations.push(format!("{path} is a symlink; its target cannot change"));
            continue;
        }
        if let Some(file) = file {
            match file.kind {
                EntryKind::Symlink => {
                    violations.push(format!("{path} would become a symlink"));
                }
                EntryKind::Executable if before != Some(EntryKind::Executable) => {
                    violations.push(format!("{path} would become executable"));
                }
                _ => {}
            }
        }
    }
    violations
}
