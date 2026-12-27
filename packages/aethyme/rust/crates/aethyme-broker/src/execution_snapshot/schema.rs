//! The snapshot schema and the execution specification.

use super::*;

pub(super) static SCHEMA: RecordSchema = RecordSchema {
    name: SCHEMA_NAME,
    fields: &[
        FieldSpec {
            name: "target_revision",
            required: true,
            kind: FieldKind::String,
            capability: None,
        },
        FieldSpec {
            name: "spec",
            required: true,
            kind: FieldKind::Opaque,
            capability: None,
        },
    ],
    capabilities: &[],
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandSpec {
    /// Absolute executable in the pinned container image. This is an operator
    /// recipe; a candidate-controlled script is not an independent oracle.
    pub program: String,
    pub arguments: Vec<String>,
    pub environment: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceLimits {
    pub timeout_ms: u64,
    pub memory_bytes: u64,
    pub output_bytes: u64,
    pub pids: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinuxProfile {
    /// Exact local Docker image identities, never mutable tags.
    pub build_image: String,
    pub verifier_image: String,
    pub architecture: String,
    /// Approved runtime/configuration descriptor. #671 verifies actual runtime.
    pub runtime_profile: String,
    pub build_limits: ResourceLimits,
    pub verifier_limits: ResourceLimits,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preparation {
    /// Identity of the allowlisted preparation recipe; declaring it does not
    /// prove execution. The supervisor supplies the observation in #671.
    pub recipe: String,
    pub inputs: Vec<String>,
    pub materialized_source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionSpec {
    pub candidate_source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preparation: Option<Preparation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dependencies: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub configuration: Option<String>,
    pub harness: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dataset: Option<String>,
    pub assertion_inventory: String,
    pub materialization_profile: String,
    pub profile: LinuxProfile,
    pub build: CommandSpec,
    pub verify: CommandSpec,
}
