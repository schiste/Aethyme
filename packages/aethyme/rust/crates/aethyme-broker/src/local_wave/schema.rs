//! The record schemas and names of a wave.

use super::*;

pub(super) const COMPOSITION_SOURCE_SCHEMA_NAME: &str =
    "aethyme.local-composition-source/experimental-v0";

pub(super) const COMPOSITION_SOURCE_MAX_BYTES: usize = 1 << 20;

pub(super) const ACCEPTED_BASELINE_TEXT_PROFILE: &str =
    "aethyme.compose.git-merge-file/accepted-baseline-v0";

pub(super) const CONFLICT_PLAN_SCHEMA_NAME: &str = "aethyme.local-conflict-plan/experimental-v0";

pub(super) const CONFLICT_SOURCE_SCHEMA_NAME: &str =
    "aethyme.local-conflict-source/experimental-v0";

pub(super) const CONFLICT_SOURCE_MAX_BYTES: usize = 4 << 20;

pub(super) const SCHEMA_NAME: &str = "aethyme.local-wave/provisional-v0";

pub(super) static SCHEMA: RecordSchema = RecordSchema {
    name: SCHEMA_NAME,
    fields: &[FieldSpec {
        name: "spec",
        required: true,
        kind: FieldKind::Opaque,
        capability: None,
    }],
    capabilities: &[],
};

pub(super) static COMPOSITION_SOURCE_SCHEMA: RecordSchema = RecordSchema {
    name: COMPOSITION_SOURCE_SCHEMA_NAME,
    fields: &[
        FieldSpec {
            name: "version",
            required: true,
            kind: FieldKind::Integer,
            capability: None,
        },
        FieldSpec {
            name: "wave",
            required: true,
            kind: FieldKind::String,
            capability: None,
        },
        FieldSpec {
            name: "revision",
            required: true,
            kind: FieldKind::String,
            capability: None,
        },
        FieldSpec {
            name: "profile",
            required: true,
            kind: FieldKind::String,
            capability: None,
        },
        FieldSpec {
            name: "request",
            required: true,
            kind: FieldKind::Opaque,
            capability: None,
        },
        FieldSpec {
            name: "composition",
            required: true,
            kind: FieldKind::Opaque,
            capability: None,
        },
        FieldSpec {
            name: "requirements",
            required: true,
            kind: FieldKind::Opaque,
            capability: None,
        },
    ],
    capabilities: &[],
};

pub(super) static CONFLICT_PLAN_SCHEMA: RecordSchema = RecordSchema {
    name: CONFLICT_PLAN_SCHEMA_NAME,
    fields: &[
        FieldSpec {
            name: "version",
            required: true,
            kind: FieldKind::Integer,
            capability: None,
        },
        FieldSpec {
            name: "wave",
            required: true,
            kind: FieldKind::String,
            capability: None,
        },
        FieldSpec {
            name: "revision",
            required: true,
            kind: FieldKind::String,
            capability: None,
        },
        FieldSpec {
            name: "profile",
            required: true,
            kind: FieldKind::String,
            capability: None,
        },
        FieldSpec {
            name: "engine",
            required: true,
            kind: FieldKind::Opaque,
            capability: None,
        },
        FieldSpec {
            name: "policy",
            required: true,
            kind: FieldKind::Opaque,
            capability: None,
        },
        FieldSpec {
            name: "request",
            required: true,
            kind: FieldKind::Opaque,
            capability: None,
        },
        FieldSpec {
            name: "selected",
            required: true,
            kind: FieldKind::Opaque,
            capability: None,
        },
        FieldSpec {
            name: "prior_completion",
            required: false,
            kind: FieldKind::String,
            capability: None,
        },
        FieldSpec {
            name: "order",
            required: true,
            kind: FieldKind::Opaque,
            capability: None,
        },
        FieldSpec {
            name: "conflicts",
            required: true,
            kind: FieldKind::Opaque,
            capability: None,
        },
        FieldSpec {
            name: "requirements",
            required: true,
            kind: FieldKind::Opaque,
            capability: None,
        },
        FieldSpec {
            name: "usage",
            required: true,
            kind: FieldKind::Opaque,
            capability: None,
        },
    ],
    capabilities: &[],
};

pub(super) static CONFLICT_SOURCE_SCHEMA: RecordSchema = RecordSchema {
    name: CONFLICT_SOURCE_SCHEMA_NAME,
    fields: &[
        FieldSpec {
            name: "version",
            required: true,
            kind: FieldKind::Integer,
            capability: None,
        },
        FieldSpec {
            name: "wave",
            required: true,
            kind: FieldKind::String,
            capability: None,
        },
        FieldSpec {
            name: "revision",
            required: true,
            kind: FieldKind::String,
            capability: None,
        },
        FieldSpec {
            name: "request",
            required: true,
            kind: FieldKind::Opaque,
            capability: None,
        },
        FieldSpec {
            name: "plan",
            required: true,
            kind: FieldKind::Opaque,
            capability: None,
        },
    ],
    capabilities: &[],
};
