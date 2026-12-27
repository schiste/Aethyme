//! Reading a revision record.

use super::*;

impl ContributionRevision {
    pub fn from_record(input: &[u8]) -> Result<(Self, RecordId), ContributionRevisionError> {
        if input.len() > MAX_CONTRIBUTION_REVISION_BYTES {
            return Err(ContributionRevisionError::TooLarge(input.len()));
        }
        let Value::Object(raw) = canonical_json::parse(input)? else {
            return Err(ContributionRevisionError::NotAnObject);
        };
        const ALLOWED: &[&str] = &[
            "schema",
            "project_id",
            "contribution_id",
            "capture_record_id",
            "base",
            "result",
            "source_changes",
            "brief_record_id",
            "brief_object_sha256",
            "depends_on",
        ];
        if let Some((name, _)) = raw.iter().find(|(name, _)| !ALLOWED.contains(name)) {
            return Err(ContributionRevisionError::UnknownField(name.to_string()));
        }
        let record = Record::decode(input, &[&CONTRIBUTION_REVISION_SCHEMA])?;
        let project_id = ProjectId::parse(&required_string(&record, "project_id")?)?;
        let contribution_id = ContributionId::parse(&required_string(&record, "contribution_id")?)?;
        let capture_record_id = RecordId::parse(&required_string(&record, "capture_record_id")?)?;
        let base = SourceSnapshotId::parse(&required_string(&record, "base")?)?;
        let result = SourceSnapshotId::parse(&required_string(&record, "result")?)?;
        let Value::Array(source_changes) = record.get("source_changes").expect("schema checked")
        else {
            return Err(ContributionRevisionError::WrongFieldType("source_changes"));
        };
        let Value::Array(dependencies) = record.get("depends_on").expect("schema checked") else {
            return Err(ContributionRevisionError::WrongFieldType("depends_on"));
        };
        let depends_on = dependencies
            .iter()
            .map(|value| match value {
                Value::String(id) => RecordId::parse(id).map_err(ContributionRevisionError::Record),
                _ => Err(ContributionRevisionError::WrongFieldType("depends_on")),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let brief_record_id = optional_string(&record, "brief_record_id")?;
        let brief_object_sha256 = optional_string(&record, "brief_object_sha256")?;
        let brief = match (brief_record_id, brief_object_sha256) {
            (None, None) => None,
            (Some(id), Some(sha)) => Some(BriefReference::new(RecordId::parse(&id)?, sha)?),
            _ => return Err(ContributionRevisionError::IncompleteBriefReference),
        };
        let revision = Self::new(
            project_id,
            contribution_id,
            capture_record_id,
            base,
            result,
            source_changes.clone(),
            brief,
            depends_on,
        )?;
        let (canonical, id) = revision.to_record();
        if canonical != input {
            return Err(ContributionRevisionError::NonCanonicalRecord);
        }
        Ok((revision, id))
    }
}

pub(super) fn required_string(
    record: &Record,
    field: &'static str,
) -> Result<String, ContributionRevisionError> {
    match record.get(field) {
        Some(Value::String(value)) => Ok(value.clone()),
        _ => Err(ContributionRevisionError::WrongFieldType(field)),
    }
}

pub(super) fn optional_string(
    record: &Record,
    field: &'static str,
) -> Result<Option<String>, ContributionRevisionError> {
    match record.get(field) {
        None => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        _ => Err(ContributionRevisionError::WrongFieldType(field)),
    }
}
