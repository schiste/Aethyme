//! Writing the canonical revision record.

use super::*;

impl ContributionRevision {
    /// Canonical record bytes and their immutable revision ID.
    pub fn to_record(&self) -> (Vec<u8>, RecordId) {
        let bytes = self.canonical_record_bytes();
        let record = Record::decode(&bytes, &[&CONTRIBUTION_REVISION_SCHEMA])
            .expect("the constructor admits only canonical-profile contribution revisions");
        (bytes, record.id())
    }

    fn canonical_record_bytes(&self) -> Vec<u8> {
        self.canonical_record_value(Value::Array(self.source_changes.clone()))
            .to_canonical_bytes()
    }

    pub(super) fn canonical_record_value(&self, source_changes: Value) -> Value {
        let mut fields = vec![
            ("schema".into(), text(CONTRIBUTION_REVISION_SCHEMA_NAME)),
            ("project_id".into(), text(self.project_id.as_str())),
            (
                "contribution_id".into(),
                text(self.contribution_id.as_str()),
            ),
            (
                "capture_record_id".into(),
                text(self.capture_record_id.as_str()),
            ),
            ("base".into(), text(self.base.as_str())),
            ("result".into(), text(self.result.as_str())),
            ("source_changes".into(), source_changes),
            (
                "depends_on".into(),
                Value::Array(self.depends_on.iter().map(|id| text(id.as_str())).collect()),
            ),
        ];
        if let Some(brief) = &self.brief {
            fields.push(("brief_record_id".into(), text(brief.record_id.as_str())));
            fields.push(("brief_object_sha256".into(), text(&brief.object_sha256)));
        }
        Value::Object(Object::new(fields).expect("distinct contribution revision fields"))
    }
}

fn text(value: &str) -> Value {
    Value::String(value.to_string())
}
