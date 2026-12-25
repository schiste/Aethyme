//! Parsing a recorded request.

use super::*;

pub(super) fn load_request_from_bytes(
    store: &CollaborationStore,
    repo: Option<&Path>,
    record: &RecordRef,
    bytes: &[u8],
) -> Result<ResolutionRequest, ResolutionError> {
    let decoded = Record::decode(bytes, &[&RESOLUTION_REQUEST_SCHEMA])
        .map_err(|error| invalid(format!("resolution request record: {error}")))?;
    let mismatch = |detail: String| ResolutionError::RecordMismatch {
        record: record.id.as_str().to_string(),
        detail,
    };
    if decoded.id() != record.id || decoded.canonical_bytes() != bytes {
        return Err(ResolutionError::Archive(ArchiveError::CorruptObject {
            digest: record.object.hex(),
        }));
    }
    let string = |name: &str| -> Result<String, ResolutionError> {
        match decoded.get(name) {
            Some(Value::String(value)) => Ok(value.clone()),
            _ => Err(mismatch(format!("{name} is missing"))),
        }
    };
    let array = |name: &str| -> Result<Vec<Value>, ResolutionError> {
        match decoded.get(name) {
            Some(Value::Array(values)) => Ok(values.clone()),
            _ => Err(mismatch(format!("{name} is missing"))),
        }
    };
    let strings = |name: &str| -> Result<Vec<String>, ResolutionError> {
        array(name)?
            .into_iter()
            .map(|value| match value {
                Value::String(value) => Ok(value),
                _ => Err(mismatch(format!("{name} holds a non-string"))),
            })
            .collect()
    };
    let snapshot = |value: &str| {
        SourceSnapshotId::parse(value).map_err(|_| mismatch(format!("{value} is not a snapshot")))
    };
    let commit = |value: &str| {
        CommitOid::parse(value).map_err(|_| mismatch(format!("{value} is not a commit")))
    };
    let members_of_record = |name: &str| -> Result<Vec<GroupMember>, ResolutionError> {
        let mut members = Vec::new();
        for value in array(name)? {
            let Value::Object(member) = value else {
                return Err(mismatch(format!("{name} holds a non-object")));
            };
            let get = |key: &str| match member.get(key) {
                Some(Value::String(value)) => Ok(value.clone()),
                _ => Err(mismatch(format!("a member of {name} has no {key}"))),
            };
            let lineage = RecordId::parse(&get("lineage")?)
                .map_err(|_| mismatch(format!("a member of {name} has a malformed lineage")))?;
            let retained = collaboration_archive::retained_contribution(store, &lineage)?
                .ok_or_else(|| mismatch(format!("{} is no longer retained", lineage.as_str())))?;
            if retained.base.snapshot_id.as_str() != get("base")?
                || retained.result.snapshot_id.as_str() != get("result")?
            {
                return Err(mismatch(format!(
                    "{} does not match its archived lineage",
                    get("id")?
                )));
            }
            members.push(GroupMember {
                id: get("id")?,
                lineage,
                base: retained.base.snapshot_id,
                result: retained.result.snapshot_id,
                base_commit: retained.base.commit,
                result_commit: retained.result.commit,
            });
        }
        Ok(members)
    };
    let decision_members = members_of_record("decision_members")?;
    let members = members_of_record("members")?;
    let contents = members_of_record("contents")?;

    let trigger = match decoded.get("trigger") {
        Some(Value::Object(trigger)) => {
            let kind = match trigger.get("kind") {
                Some(Value::String(kind)) => kind.clone(),
                _ => String::new(),
            };
            match kind.as_str() {
                "conflict" => {
                    let Some(Value::Array(conflicts)) = trigger.get("conflicts") else {
                        return Err(mismatch("a conflict trigger without conflicts".into()));
                    };
                    let mut paths = Vec::new();
                    for conflict in conflicts {
                        let Value::Object(conflict) = conflict else {
                            return Err(mismatch("a malformed conflict".into()));
                        };
                        let get = |key: &str| match conflict.get(key) {
                            Some(Value::String(value)) => Ok(value.clone()),
                            _ => Err(mismatch(format!("a conflict has no {key}"))),
                        };
                        paths.push(ConflictPath {
                            path: get("path")?,
                            input: commit(&get("input")?)?,
                            reason: get("reason")?,
                        });
                    }
                    Trigger::Conflict(paths)
                }
                "failed_checks" => {
                    let candidate = match trigger.get("candidate") {
                        Some(Value::String(value)) => snapshot(value)?,
                        _ => return Err(mismatch("failed checks without a candidate".into())),
                    };
                    let Some(Value::Array(checks)) = trigger.get("checks") else {
                        return Err(mismatch("failed checks without checks".into()));
                    };
                    let checks = checks
                        .iter()
                        .map(|check| match check {
                            Value::String(check) => Ok(FailedCheck {
                                check: check.clone(),
                            }),
                            _ => Err(mismatch("a malformed check".into())),
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    Trigger::FailedChecks { candidate, checks }
                }
                other => return Err(mismatch(format!("unknown trigger kind {other:?}"))),
            }
        }
        _ => return Err(mismatch("trigger is missing".into())),
    };

    // The baseline and the accumulator, re-read and checked.
    let baseline_snapshot = snapshot(&string("baseline")?)?;
    let baseline_commit = commit(&string("baseline_commit")?)?;
    let mut baseline = collaboration_archive::retained(store, &baseline_snapshot)?
        .ok_or_else(|| mismatch("the baseline snapshot is no longer retained".into()))?;
    if let Some(repo) = repo
        && collaboration_archive::snapshot_of_commit(repo, &baseline_commit)?.id()
            != baseline_snapshot
    {
        return Err(mismatch(
            "the baseline commit no longer names its snapshot".into(),
        ));
    }
    baseline.commit = baseline_commit;
    if baseline.snapshot_id.as_str() != string("baseline")? {
        return Err(mismatch(
            "the baseline commit no longer names its snapshot".into(),
        ));
    }
    let accumulator_id = snapshot(&string("accumulator")?)?;
    let accumulator_commit = commit(&string("accumulator_commit")?)?;
    let mut retained = collaboration_archive::retained(store, &accumulator_id)?
        .ok_or_else(|| mismatch("the accumulator is no longer retained".into()))?;
    if let Some(repo) = repo
        && collaboration_archive::snapshot_of_commit(repo, &accumulator_commit)?.id()
            != accumulator_id
    {
        return Err(mismatch(
            "the accumulator commit does not name its snapshot".into(),
        ));
    }
    retained.commit = accumulator_commit;
    let accumulator = retained;
    if let Trigger::FailedChecks { candidate, .. } = &trigger
        && *candidate != accumulator.snapshot_id
    {
        return Err(mismatch(
            "the failing candidate is not the accumulator".into(),
        ));
    }

    let mut requirements = Vec::new();
    for value in array("requirements")? {
        let Value::Object(requirement) = value else {
            return Err(mismatch("a malformed requirement".into()));
        };
        let id = match requirement.get("id") {
            Some(Value::String(id)) => id.clone(),
            _ => return Err(mismatch("a requirement without an id".into())),
        };
        let path = match requirement.get("path") {
            Some(Value::String(path)) => Some(normalize_path(path)?),
            None => None,
            _ => return Err(mismatch("a malformed requirement path".into())),
        };
        requirements.push(RequirementRef { id, path });
    }
    let preference = match decoded.get("preference") {
        Some(Value::Object(preference)) => {
            let get = |key: &str| match preference.get(key) {
                Some(Value::String(value)) => Ok(value.clone()),
                _ => Err(mismatch(format!("a preference without {key}"))),
            };
            Some(Preference {
                authorized_by: get("authorized_by")?,
                prefer: get("prefer")?,
            })
        }
        None => None,
        _ => return Err(mismatch("a malformed preference".into())),
    };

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
    if string("kind")? != assembled.decision.kind
        || string("decision")? != assembled.decision.key()
        || strings("decision_paths")?
            != assembled.decision.paths.iter().cloned().collect::<Vec<_>>()
    {
        return Err(mismatch(
            "the decision does not match its contributions".into(),
        ));
    }
    if strings("scope")? != assembled.scope {
        return Err(mismatch(
            "the scope does not match the members' changes".into(),
        ));
    }
    if strings("protected")? != assembled.protection.describe() {
        return Err(mismatch(
            "the protected paths do not match the baseline's policy".into(),
        ));
    }
    Ok(ResolutionRequest {
        record: Some(record.clone()),
        ..assembled
    })
}
