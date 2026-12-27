//! The record schemas of this module.

use super::*;

pub(super) const fn field(name: &'static str, kind: FieldKind, required: bool) -> FieldSpec {
    FieldSpec {
        name,
        required,
        kind,
        capability: None,
    }
}

pub static CANDIDATE_MANIFEST_SCHEMA: RecordSchema = RecordSchema {
    name: CANDIDATE_MANIFEST_SCHEMA_NAME,
    fields: &[
        field("outcome", FieldKind::String, true),
        field("profile", FieldKind::String, true),
        field("baseline_commit", FieldKind::String, true),
        field("baseline", FieldKind::String, false),
        field("baseline_unreadable", FieldKind::String, false),
        field("inputs", FieldKind::Opaque, true),
        field("order", FieldKind::Opaque, true),
        field("recipe", FieldKind::String, false),
        field("subject", FieldKind::String, false),
        field("candidate_commit", FieldKind::String, false),
        field("mode", FieldKind::String, false),
        field("requires_verification", FieldKind::Boolean, true),
        field("unresolved", FieldKind::Opaque, true),
        field("detail", FieldKind::String, false),
    ],
    capabilities: &[],
};

pub static RESOLUTION_REQUEST_SCHEMA: RecordSchema = RecordSchema {
    name: RESOLUTION_REQUEST_SCHEMA_NAME,
    fields: &[
        field("kind", FieldKind::String, true),
        field("decision", FieldKind::String, true),
        field("decision_members", FieldKind::Opaque, true),
        field("decision_paths", FieldKind::Opaque, true),
        field("members", FieldKind::Opaque, true),
        field("contents", FieldKind::Opaque, true),
        field("trigger", FieldKind::Opaque, true),
        field("baseline", FieldKind::String, true),
        field("baseline_commit", FieldKind::String, true),
        field("accumulator", FieldKind::String, true),
        field("accumulator_commit", FieldKind::String, true),
        field("requirements", FieldKind::Opaque, true),
        field("scope", FieldKind::Opaque, true),
        field("protected", FieldKind::Opaque, true),
        field("preference", FieldKind::Opaque, false),
    ],
    capabilities: &[],
};

pub static SYNTHESIZED_GROUP_SCHEMA: RecordSchema = RecordSchema {
    name: SYNTHESIZED_GROUP_SCHEMA_NAME,
    fields: &[
        field("request", FieldKind::String, true),
        field("decision", FieldKind::String, true),
        field("constituents", FieldKind::Opaque, true),
        field("contents", FieldKind::Opaque, true),
        field("derived_from", FieldKind::Opaque, true),
        field("resolver", FieldKind::Opaque, true),
        field("brief", FieldKind::String, false),
        field("attempt", FieldKind::Integer, true),
        field("baseline", FieldKind::String, true),
        field("accumulator", FieldKind::String, true),
        field("candidate", FieldKind::String, true),
        field("candidate_commit", FieldKind::String, true),
        field("profile", FieldKind::String, true),
        field("requires_verification", FieldKind::Boolean, true),
    ],
    capabilities: &[],
};
