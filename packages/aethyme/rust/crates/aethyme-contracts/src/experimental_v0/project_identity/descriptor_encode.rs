//! Writing the canonical descriptor record.

use super::*;

impl ProjectDescriptor {
    /// Canonical descriptor bytes and their immutable RecordId.
    pub fn to_record(&self) -> (Vec<u8>, RecordId) {
        let bytes = self.canonical_bytes();
        let record = Record::decode(&bytes, &[&PROJECT_DESCRIPTOR_SCHEMA])
            .expect("descriptor constructors enforce the canonical record profile");
        (bytes, record.id())
    }

    pub(super) fn canonical_bytes(&self) -> Vec<u8> {
        let files = self
            .files
            .iter()
            .map(|file| {
                descriptor_file_value(&file.path, file.kind, &file.content_sha256, &file.file_id)
            })
            .collect();
        descriptor_value(
            &self.project_id,
            &self.anchor_commit,
            &self.anchor_snapshot,
            Value::Array(files),
        )
        .to_canonical_bytes()
    }
}

pub(super) fn descriptor_file_value(
    path: &[u8],
    kind: EntryKind,
    content_sha256: &[u8; 32],
    file_id: &FileId,
) -> Value {
    Value::Object(
        Object::new(vec![
            ("path_hex".into(), text(&HEXLOWER.encode(path))),
            ("mode".into(), text(kind.git_mode())),
            (
                "content_sha256".into(),
                text(&HEXLOWER.encode(content_sha256)),
            ),
            ("file_id".into(), text(file_id.as_str())),
        ])
        .expect("distinct file fields"),
    )
}

pub(super) fn descriptor_value(
    project_id: &ProjectId,
    anchor_commit: &str,
    anchor_snapshot: &SourceSnapshotId,
    files: Value,
) -> Value {
    let fields = vec![
        ("schema".into(), text(PROJECT_DESCRIPTOR_SCHEMA_NAME)),
        ("project_id".into(), text(project_id.as_str())),
        ("anchor_commit".into(), text(anchor_commit)),
        ("anchor_snapshot".into(), text(anchor_snapshot.as_str())),
        (
            "source_binding".into(),
            text(&format!("git-commit:{anchor_commit}")),
        ),
        ("policy_location".into(), text(PROJECT_POLICY_PATH)),
        ("acceptance_target".into(), text("unbound")),
        ("visibility_boundary".into(), text("local")),
        ("files".into(), files),
    ];
    Value::Object(Object::new(fields).expect("distinct descriptor fields"))
}
