//! Reading a descriptor record.

use super::*;

impl ProjectDescriptor {
    pub fn from_record(input: &[u8]) -> Result<(Self, RecordId), ProjectIdentityError> {
        if input.len() > MAX_DESCRIPTOR_BYTES {
            return Err(ProjectIdentityError::DescriptorTooLarge { bytes: input.len() });
        }
        let Value::Object(raw) = canonical_json::parse(input)? else {
            return Err(ProjectIdentityError::NotAnObject);
        };
        let allowed = [
            "schema",
            "requires",
            "extensions",
            "project_id",
            "anchor_commit",
            "anchor_snapshot",
            "source_binding",
            "policy_location",
            "acceptance_target",
            "visibility_boundary",
            "files",
        ];
        if let Some((name, _)) = raw.iter().find(|(name, _)| !allowed.contains(name)) {
            return Err(ProjectIdentityError::UnknownField(name.to_string()));
        }
        // This experimental descriptor is a closed profile. The generic
        // record envelope can carry extensions, but this typed value cannot
        // yet preserve them, so accepting one would change the RecordId on
        // re-encoding.
        if raw.get("extensions").is_some() {
            return Err(ProjectIdentityError::ExtensionsUnsupported);
        }
        let record = Record::decode(input, &[&PROJECT_DESCRIPTOR_SCHEMA])?;
        let project_id = ProjectId::parse(&required_string(&record, "project_id")?)?;
        let anchor_commit = required_string(&record, "anchor_commit")?;
        validate_commit(&anchor_commit)?;
        let anchor_snapshot =
            SourceSnapshotId::parse(&required_string(&record, "anchor_snapshot")?)
                .map_err(|error| ProjectIdentityError::InvalidAnchor(error.to_string()))?;
        if required_string(&record, "source_binding")? != format!("git-commit:{anchor_commit}")
            || required_string(&record, "policy_location")? != PROJECT_POLICY_PATH
            || required_string(&record, "acceptance_target")? != "unbound"
            || required_string(&record, "visibility_boundary")? != "local"
        {
            return Err(ProjectIdentityError::InvalidDescriptorBoundary);
        }
        let Value::Array(values) = record.get("files").expect("schema checked") else {
            return Err(ProjectIdentityError::WrongFieldType("files"));
        };
        if values.len() > MAX_DESCRIPTOR_FILES {
            return Err(ProjectIdentityError::TooManyFiles {
                count: values.len(),
            });
        }
        let mut files = Vec::with_capacity(values.len());
        let mut previous_path: Option<Vec<u8>> = None;
        for value in values {
            let Value::Object(entry) = value else {
                return Err(ProjectIdentityError::WrongFileEntry);
            };
            const FILE_FIELDS: &[&str] = &["path_hex", "mode", "content_sha256", "file_id"];
            if let Some((name, _)) = entry.iter().find(|(name, _)| !FILE_FIELDS.contains(name)) {
                return Err(ProjectIdentityError::UnknownFileField(name.to_string()));
            }
            let path = decode_hex(required_object_string(entry, "path_hex")?, "path_hex")?;
            let mode = required_object_string(entry, "mode")?;
            let kind = EntryKind::from_git_mode(&mode)
                .map_err(|error| ProjectIdentityError::InvalidFileEntry(error.to_string()))?;
            let digest_bytes = decode_hex(
                required_object_string(entry, "content_sha256")?,
                "content_sha256",
            )?;
            let content_sha256: [u8; 32] = digest_bytes.try_into().map_err(|_| {
                ProjectIdentityError::InvalidFileEntry("content digest must be 32 bytes".into())
            })?;
            if previous_path
                .as_ref()
                .is_some_and(|previous| previous >= &path)
            {
                return Err(ProjectIdentityError::NonCanonicalFileOrder);
            }
            previous_path = Some(path.clone());
            let file_id = FileId::parse(&required_object_string(entry, "file_id")?)?;
            files.push(EnrolledFile {
                path,
                kind,
                content_sha256,
                file_id,
            });
        }
        let descriptor = Self {
            project_id,
            anchor_commit,
            anchor_snapshot,
            files,
        };
        descriptor.validate()?;
        Ok((descriptor, record.id()))
    }
}

pub(super) fn required_string(
    record: &Record,
    name: &'static str,
) -> Result<String, ProjectIdentityError> {
    match record.get(name) {
        Some(Value::String(value)) => Ok(value.clone()),
        _ => Err(ProjectIdentityError::WrongFieldType(name)),
    }
}

fn required_object_string(
    object: &Object,
    name: &'static str,
) -> Result<String, ProjectIdentityError> {
    match object.get(name) {
        Some(Value::String(value)) => Ok(value.clone()),
        _ => Err(ProjectIdentityError::InvalidFileEntry(format!(
            "field {name} must be a string"
        ))),
    }
}

fn decode_hex(value: String, field: &'static str) -> Result<Vec<u8>, ProjectIdentityError> {
    HEXLOWER.decode(value.as_bytes()).map_err(|_| {
        ProjectIdentityError::InvalidFileEntry(format!("{field} must be lowercase hex"))
    })
}
