//! Affected gate runner (Phase 4): `.aethyme/gates.toml` config,
//! glob-triggered selection, cheap-first execution with a tree-hash
//! result cache, and cancellation of runs superseded by newer trees.
//!
//! Config format:
//!
//! ```toml
//! [[gate]]
//! name = "cargo-test"
//! command = "cargo test --workspace"
//! cost = 2                     # ascending = cheaper first (default 0)
//! triggers = ["**/*.rs", "Cargo.toml"]   # empty/missing = always runs
//! cache = true                 # false for gates that read commit metadata
//! resource_ttl_seconds = 300
//!
//! [[gate.resources]]
//! key = "database_port"
//! kind = "tcp_port"
//! start = 55000
//! end = 55999
//! ```
//!
//! Selection policy is deliberately over-selecting: a gate with no
//! triggers matches every diff, and an unparseable glob fails config
//! validation rather than silently never matching.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use globset::{Glob, GlobSet, GlobSetBuilder};
use sha2::{Digest, Sha256};

use crate::clock::epoch_ms;
use crate::git::GitRepo;
use crate::store::BrokerStore;
use crate::types::{GateEnvironment, GateFailureClass, GateStatus, NewGateResult};

pub(crate) mod bounded_log;
mod vitest_summary;

pub const GATES_CONFIG_RELPATH: &str = ".aethyme/gates.toml";
pub const GATE_SCOPE_MANIFEST_SCHEMA_VERSION: u32 = 3;

/// Whether a gate run may reuse a conclusive result for the same tree.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CachePolicy {
    #[default]
    Use,
    Bypass,
}

#[derive(Debug, thiserror::Error)]
pub enum GateConfigError {
    #[error("no gates config at {0} (create it to define gates)")]
    Missing(PathBuf),
    #[error("gates.toml: {0}")]
    Parse(String),
    /// Two format twins, or a YAML file outside the strict subset (#1223).
    #[error("{0}")]
    Config(Box<aethyme_config::ConfigSourceError>),
    #[error("gate {gate:?}: invalid trigger glob {glob:?}: {message}")]
    BadGlob {
        gate: String,
        glob: String,
        message: String,
    },
    #[error("gate {gate:?}: invalid host resource profile: {message}")]
    BadResources { gate: String, message: String },
    #[error("gate {gate:?}: invalid timeout_seconds: {message}")]
    BadTimeout { gate: String, message: String },
}

/// One configured gate, with its compiled trigger set.
#[derive(Debug, Clone)]
pub struct Gate {
    pub name: String,
    pub command: String,
    pub content_gate_v1: bool,
    /// Run only when explicitly requested or when all gates are run.
    pub explicit_only: bool,
    pub cost: i64,
    pub triggers: Vec<String>,
    pub cache: bool,
    /// Optional native execution deadline. Absence preserves the historical
    /// unbounded behavior and is surfaced by the advisory gate doctor.
    pub timeout_seconds: Option<u64>,
    pub resources: Vec<crate::HostResourceRequirement>,
    pub resource_ttl_seconds: u64,
    /// Maximum time to wait for a contended host resource bundle. Zero
    /// preserves the historical fail-fast behavior.
    pub resource_wait_seconds: u64,
    /// Load-admission threshold (1-minute load average per logical CPU).
    /// See [`crate::gate_admission`] for which gates are admitted by load.
    pub max_load_per_cpu: Option<f64>,
    pub managed_cache: Option<ManagedGateCache>,
    pub definition_hash: String,
    matcher: Option<GlobSet>,
}

/// Redacted, portable gate definition for selection and routing consumers.
/// The executable command is deliberately excluded; its opaque definition
/// hash still lets consumers detect drift from the broker's execution policy.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GateScopeDefinition {
    pub name: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub explicit_only: bool,
    pub cost: i64,
    pub triggers: Vec<String>,
    pub cache: bool,
    #[serde(default)]
    pub timeout_seconds: Option<u64>,
    pub resources: Vec<crate::HostResourceRequirement>,
    pub resource_ttl_seconds: u64,
    pub resource_wait_seconds: u64,
    pub managed_cache: Option<ManagedGateCache>,
    pub execution_definition_hash: String,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SemanticGateScopeContract {
    pub mode: String,
    pub enforced: bool,
    pub frontier_max_depth: usize,
    pub frontier_max_nodes: usize,
    pub result_limit: usize,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GraphIntegrityScopeContract {
    pub authority: crate::GraphAuthority,
    pub enforced: bool,
    pub repository: Option<String>,
    pub policy_sha256: String,
    pub checker_version: String,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GateScopeManifest {
    pub schema_version: u32,
    pub manifest_sha256: String,
    pub gates: Vec<GateScopeDefinition>,
    pub semantic_advice: SemanticGateScopeContract,
    pub graph_integrity: GraphIntegrityScopeContract,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GateScopeSelection {
    pub gate: String,
    pub triggered_by: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GateScopeEvaluation {
    pub schema_version: u32,
    pub manifest_sha256: String,
    pub base_sha: String,
    pub head_sha: String,
    pub changed_paths: Vec<String>,
    pub selected_gates: Vec<GateScopeSelection>,
    pub graph_integrity: GraphIntegrityScopeContract,
    pub semantic_suggestions_enforced: bool,
    pub semantic_suggestions_included: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum GateScopeError {
    #[error("cannot resolve {role} ref {reference:?} to a commit")]
    MissingRef {
        role: &'static str,
        reference: String,
    },
    #[error("exact head {head_sha} has no {path}")]
    MissingConfiguration { head_sha: String, path: String },
    #[error(
        "gate scope manifest schema {actual} is newer or unsupported; this binary reads schema {supported}"
    )]
    UnsupportedManifestSchema { actual: u32, supported: u32 },
    #[error("gate scope manifest digest does not match its normalized contents")]
    ManifestDigestMismatch,
    #[error(transparent)]
    Config(#[from] GateConfigError),
    #[error(transparent)]
    Git(#[from] crate::GitError),
}

fn is_false(value: &bool) -> bool {
    !value
}

/// A broker-owned, repository-scoped artifact cache used by one gate.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ManagedGateCache {
    /// Stable logical name. It is never interpreted as a filesystem path.
    pub key: String,
    /// Rotate the cache before a run when its stored bytes exceed this bound.
    pub max_bytes: u64,
}

impl Gate {
    /// Whether this gate is triggered by `path`. No triggers = always.
    pub fn matches(&self, path: &str) -> bool {
        match &self.matcher {
            None => true,
            Some(set) => set.is_match(path),
        }
    }

    /// The longest deadline this gate's command can run under: its
    /// `timeout_seconds`, scaled by the largest load multiplier admission
    /// allows (its load threshold, capped at four times) when it is
    /// load-admitted. `None` for a gate with no timeout. A gate waiting for a
    /// resource this gate holds may wait this long for one run of it.
    pub fn longest_timeout_seconds(&self) -> Option<u64> {
        crate::gate_admission::timeout_seconds_for_load(
            self.timeout_seconds,
            self.cost,
            self.max_load_per_cpu,
            Some(f64::MAX),
            Some(1),
        )
    }
}

/// An upper bound, in seconds, on one verification that runs every gate in
/// `gates` in turn, each waiting as long as admission allows (host load, then
/// its resource wait and a bounded wait for a verification slot, once plus
/// once per allowed re-queue) and then running to its longest deadline. A gate
/// with no timeout adds only its waits. Followers of a queued batch wait this
/// long for a live leader.
pub(crate) fn longest_verification_seconds(gates: &[Gate]) -> u64 {
    let rounds = u64::from(MAX_SLOT_WAIT_REQUEUES) + 1;
    gates
        .iter()
        .map(|gate| {
            let round = gate
                .resource_wait_seconds
                .saturating_add(SLOT_WAIT_WHILE_HOLDING_ADMISSION.as_secs());
            crate::gate_admission::load_wait_bound(gate)
                .as_secs()
                .saturating_add(round.saturating_mul(rounds))
                .saturating_add(gate.longest_timeout_seconds().unwrap_or(0))
        })
        .fold(0, u64::saturating_add)
}

/// Load and validate `.aethyme/gates.toml`, sorted cheap-first.
pub fn load_gates(main_root: &Path) -> Result<Vec<Gate>, GateConfigError> {
    // `.aethyme/gates.toml`, `.yaml` or `.yml` (#1223); two twins is an error
    // naming both, from every command that loads gates.
    match aethyme_config::read_config_toml(&main_root.join(aethyme_config::CONFIG_DIR), "gates") {
        Ok(Some((_, text))) => parse_gates(&text),
        Ok(None) => Err(GateConfigError::Missing(
            main_root.join(GATES_CONFIG_RELPATH),
        )),
        Err(error) => Err(GateConfigError::Config(Box::new(error))),
    }
}

/// Parse and normalize gate configuration already read from an exact source
/// tree. This is shared by ordinary checkout loading and exact-ref evaluation.
pub fn parse_gates(text: &str) -> Result<Vec<Gate>, GateConfigError> {
    let value: toml::Value = text
        .parse()
        .map_err(|err: toml::de::Error| GateConfigError::Parse(err.to_string()))?;
    let entries = value
        .get("gate")
        .and_then(|gates| gates.as_array())
        .ok_or_else(|| GateConfigError::Parse("expected at least one [[gate]] table".into()))?;

    let mut gates = Vec::new();
    for entry in entries {
        let name = entry
            .get("name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| GateConfigError::Parse("gate missing string field 'name'".into()))?
            .to_string();
        let kind = match entry.get("kind") {
            None => "command",
            Some(value) => value.as_str().ok_or_else(|| {
                GateConfigError::Parse(format!("gate {name:?} kind must be a string"))
            })?,
        };
        let content_gate_v1 = match kind {
            "command" => false,
            "content-gate-v1" => true,
            _ => {
                return Err(GateConfigError::Parse(format!(
                    "gate {name:?} has unsupported kind"
                )));
            }
        };
        let command = if content_gate_v1 {
            if entry.get("command").is_some() {
                return Err(GateConfigError::Parse(format!(
                    "gate {name:?}: native content gate must not specify command"
                )));
            }
            let manifest = entry
                .get("manifest")
                .and_then(toml::Value::as_str)
                .filter(|s| !s.is_empty() && !s.contains('\0'))
                .ok_or_else(|| {
                    GateConfigError::Parse(format!("gate {name:?} requires a manifest path"))
                })?;
            format!(
                "aethyme content-gate run '{}'",
                manifest.replace('\'', "'\\''")
            )
        } else {
            entry
                .get("command")
                .and_then(toml::Value::as_str)
                .ok_or_else(|| {
                    GateConfigError::Parse(format!("gate {name:?} missing string field 'command'"))
                })?
                .to_string()
        };
        let cost = entry.get("cost").and_then(|v| v.as_integer()).unwrap_or(0);
        let cache = match entry.get("cache") {
            Some(value) => value.as_bool().ok_or_else(|| {
                GateConfigError::Parse(format!("gate {name:?} cache must be boolean"))
            })?,
            None => !content_gate_v1,
        };
        if content_gate_v1 && cache {
            return Err(GateConfigError::Parse(format!(
                "gate {name:?}: content gate cannot use tree-only cache"
            )));
        }
        let timeout_seconds = match entry.get("timeout_seconds") {
            None => None,
            Some(value) => {
                let value = value
                    .as_integer()
                    .ok_or_else(|| GateConfigError::BadTimeout {
                        gate: name.clone(),
                        message: "must be a positive integer".into(),
                    })?;
                let value = u64::try_from(value).map_err(|_| GateConfigError::BadTimeout {
                    gate: name.clone(),
                    message: "must be a positive integer".into(),
                })?;
                if value == 0 {
                    return Err(GateConfigError::BadTimeout {
                        gate: name.clone(),
                        message: "must be greater than zero".into(),
                    });
                }
                Some(value)
            }
        };
        if content_gate_v1 && timeout_seconds.is_none() {
            return Err(GateConfigError::Parse(format!(
                "gate {name:?}: content gate requires timeout_seconds"
            )));
        }
        let explicit_only = match entry.get("explicit_only") {
            None => false,
            Some(value) => value.as_bool().ok_or_else(|| {
                GateConfigError::Parse(format!("gate {name:?}: explicit_only must be a boolean"))
            })?,
        };
        if content_gate_v1 && explicit_only {
            return Err(GateConfigError::Parse(format!(
                "gate {name:?}: content gate cannot be explicit-only"
            )));
        }
        let triggers: Vec<String> = entry
            .get("triggers")
            .and_then(|v| v.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|t| t.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        if content_gate_v1
            && entry
                .get("triggers")
                .is_some_and(|value| !value.as_array().is_some_and(Vec::is_empty))
        {
            return Err(GateConfigError::Parse(format!(
                "gate {name:?}: content gate must run for every change"
            )));
        }
        let resources: Vec<crate::HostResourceRequirement> = entry
            .get("resources")
            .cloned()
            .map(toml::Value::try_into)
            .transpose()
            .map_err(|error| GateConfigError::BadResources {
                gate: name.clone(),
                message: error.to_string(),
            })?
            .unwrap_or_default();
        let resource_ttl_seconds = entry
            .get("resource_ttl_seconds")
            .and_then(toml::Value::as_integer)
            .map(|value| {
                u64::try_from(value).map_err(|_| GateConfigError::BadResources {
                    gate: name.clone(),
                    message: "resource_ttl_seconds must be positive".into(),
                })
            })
            .transpose()?
            .unwrap_or(300);
        let resource_wait_seconds = entry
            .get("resource_wait_seconds")
            .and_then(toml::Value::as_integer)
            .map(|value| {
                u64::try_from(value).map_err(|_| GateConfigError::BadResources {
                    gate: name.clone(),
                    message: "resource_wait_seconds must be non-negative".into(),
                })
            })
            .transpose()?
            .unwrap_or(0);
        let max_load_per_cpu = crate::gate_admission::parse_max_load_per_cpu(entry, &name)?;
        let managed_cache: Option<ManagedGateCache> = entry
            .get("managed_cache")
            .cloned()
            .map(toml::Value::try_into)
            .transpose()
            .map_err(|error| GateConfigError::BadResources {
                gate: name.clone(),
                message: format!("invalid managed_cache: {error}"),
            })?;
        if content_gate_v1 && managed_cache.is_some() {
            return Err(GateConfigError::Parse(format!(
                "gate {name:?}: content gate cannot use a managed cache"
            )));
        }
        if let Some(cache) = &managed_cache {
            validate_managed_cache(cache).map_err(|message| GateConfigError::BadResources {
                gate: name.clone(),
                message,
            })?;
            if resources
                .iter()
                .any(|resource| resource.key == "managed_cache")
            {
                return Err(GateConfigError::BadResources {
                    gate: name.clone(),
                    message: "resource key 'managed_cache' is reserved by managed_cache".into(),
                });
            }
        }
        crate::validate_host_resource_requirements(&resources, resource_ttl_seconds).map_err(
            |error| GateConfigError::BadResources {
                gate: name.clone(),
                message: error.to_string(),
            },
        )?;
        let definition_hash = gate_definition_hash(
            &name,
            &command,
            cost,
            &triggers,
            cache,
            timeout_seconds,
            &resources,
            resource_ttl_seconds,
            resource_wait_seconds,
            max_load_per_cpu,
            managed_cache.as_ref(),
        );

        let matcher = if triggers.is_empty() {
            None
        } else {
            let mut builder = GlobSetBuilder::new();
            for glob in &triggers {
                builder.add(Glob::new(glob).map_err(|err| GateConfigError::BadGlob {
                    gate: name.clone(),
                    glob: glob.clone(),
                    message: err.to_string(),
                })?);
            }
            Some(builder.build().map_err(|err| GateConfigError::BadGlob {
                gate: name.clone(),
                glob: "<set>".into(),
                message: err.to_string(),
            })?)
        };
        gates.push(Gate {
            name,
            command,
            content_gate_v1,
            explicit_only,
            cost,
            triggers,
            cache,
            timeout_seconds,
            resources,
            resource_ttl_seconds,
            resource_wait_seconds,
            max_load_per_cpu,
            managed_cache,
            definition_hash,
            matcher,
        });
    }
    gates.sort_by(|a, b| a.cost.cmp(&b.cost).then(a.name.cmp(&b.name)));
    Ok(gates)
}

/// Load the selection policy from an exact committed head. This keeps the
/// external evaluator independent of dirty or ignored checkout content.
pub fn load_gates_at_commit(
    repo: &GitRepo,
    head: &str,
) -> Result<(String, Vec<Gate>), GateScopeError> {
    let head_sha = repo
        .resolve_ref(head)
        .ok_or_else(|| GateScopeError::MissingRef {
            role: "head",
            reference: head.into(),
        })?;
    let text = repo
        .config_toml_at_commit(&head_sha, "gates")?
        .ok_or_else(|| GateScopeError::MissingConfiguration {
            head_sha: head_sha.clone(),
            path: GATES_CONFIG_RELPATH.into(),
        })?;
    Ok((head_sha, parse_gates(&text)?))
}

/// Build the content-free portable manifest consumed by external validators.
pub fn gate_scope_manifest(gates: &[Gate]) -> GateScopeManifest {
    gate_scope_manifest_with_graph(gates, &crate::GraphIntegrityPolicy::default())
}

pub fn gate_scope_manifest_with_graph(
    gates: &[Gate],
    graph_policy: &crate::GraphIntegrityPolicy,
) -> GateScopeManifest {
    let definitions = gates
        .iter()
        .map(|gate| GateScopeDefinition {
            name: gate.name.clone(),
            explicit_only: gate.explicit_only,
            cost: gate.cost,
            triggers: gate.triggers.clone(),
            cache: gate.cache,
            timeout_seconds: gate.timeout_seconds,
            resources: gate.resources.clone(),
            resource_ttl_seconds: gate.resource_ttl_seconds,
            resource_wait_seconds: gate.resource_wait_seconds,
            managed_cache: gate.managed_cache.clone(),
            execution_definition_hash: gate.definition_hash.clone(),
        })
        .collect::<Vec<_>>();
    let semantic_advice = SemanticGateScopeContract {
        mode: "incoming_calls_frontier".into(),
        enforced: false,
        frontier_max_depth: crate::GRAPH_IMPACT_MAX_DEPTH,
        frontier_max_nodes: crate::GRAPH_IMPACT_MAX_NODES,
        result_limit: crate::GRAPH_IMPACT_RESULT_LIMIT,
    };
    let graph_integrity = GraphIntegrityScopeContract {
        authority: graph_policy.authority,
        enforced: graph_policy.enforces_committed_fragments(),
        repository: graph_policy.repository.clone(),
        policy_sha256: graph_policy.digest(),
        checker_version: env!("CARGO_PKG_VERSION").into(),
    };
    let manifest_sha256 =
        gate_scope_manifest_digest(&definitions, &semantic_advice, &graph_integrity);
    GateScopeManifest {
        schema_version: GATE_SCOPE_MANIFEST_SCHEMA_VERSION,
        manifest_sha256,
        gates: definitions,
        semantic_advice,
        graph_integrity,
    }
}

fn gate_scope_manifest_digest(
    definitions: &[GateScopeDefinition],
    semantic_advice: &SemanticGateScopeContract,
    graph_integrity: &GraphIntegrityScopeContract,
) -> String {
    let digest_payload = serde_json::json!({
        "schema_version": GATE_SCOPE_MANIFEST_SCHEMA_VERSION,
        "gates": definitions,
        "semantic_advice": semantic_advice,
        "graph_integrity": graph_integrity,
    });
    format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&digest_payload)
                .expect("gate scope manifest contains only serializable fields")
        )
    )
}

/// Verify a deserialized manifest before an external consumer trusts it.
pub fn verify_gate_scope_manifest(manifest: &GateScopeManifest) -> Result<(), GateScopeError> {
    if manifest.schema_version != GATE_SCOPE_MANIFEST_SCHEMA_VERSION {
        return Err(GateScopeError::UnsupportedManifestSchema {
            actual: manifest.schema_version,
            supported: GATE_SCOPE_MANIFEST_SCHEMA_VERSION,
        });
    }
    let expected = gate_scope_manifest_digest(
        &manifest.gates,
        &manifest.semantic_advice,
        &manifest.graph_integrity,
    );
    if manifest.manifest_sha256 != expected {
        return Err(GateScopeError::ManifestDigestMismatch);
    }
    Ok(())
}

/// Evaluate the same deterministic path selector used by local gate runs for
/// an exact pair of commits. Ref spellings are resolved and never echoed.
pub fn evaluate_gate_scope(
    repo: &GitRepo,
    gates: &[Gate],
    base: &str,
    head: &str,
) -> Result<GateScopeEvaluation, GateScopeError> {
    evaluate_gate_scope_with_graph(
        repo,
        gates,
        &crate::GraphIntegrityPolicy::default(),
        base,
        head,
    )
}

pub fn evaluate_gate_scope_with_graph(
    repo: &GitRepo,
    gates: &[Gate],
    graph_policy: &crate::GraphIntegrityPolicy,
    base: &str,
    head: &str,
) -> Result<GateScopeEvaluation, GateScopeError> {
    let base_sha = repo
        .resolve_ref(base)
        .ok_or_else(|| GateScopeError::MissingRef {
            role: "base",
            reference: base.into(),
        })?;
    let head_sha = repo
        .resolve_ref(head)
        .ok_or_else(|| GateScopeError::MissingRef {
            role: "head",
            reference: head.into(),
        })?;
    let mut changed_paths = repo.gate_scope_changed_between(&base_sha, &head_sha)?;
    changed_paths.sort();
    changed_paths.dedup();
    let selected_gates = select_gates(gates, &changed_paths)
        .into_iter()
        .map(|selection| GateScopeSelection {
            gate: selection.gate.name.clone(),
            reason: if selection.triggered_by.is_some() {
                "path_trigger".into()
            } else {
                "always".into()
            },
            triggered_by: selection.triggered_by,
        })
        .collect();
    let manifest = gate_scope_manifest_with_graph(gates, graph_policy);
    Ok(GateScopeEvaluation {
        schema_version: GATE_SCOPE_MANIFEST_SCHEMA_VERSION,
        manifest_sha256: manifest.manifest_sha256,
        base_sha,
        head_sha,
        changed_paths,
        selected_gates,
        graph_integrity: manifest.graph_integrity,
        semantic_suggestions_enforced: false,
        semantic_suggestions_included: false,
    })
}

#[allow(clippy::too_many_arguments)]
fn gate_definition_hash(
    name: &str,
    command: &str,
    cost: i64,
    triggers: &[String],
    cache: bool,
    timeout_seconds: Option<u64>,
    resources: &[crate::HostResourceRequirement],
    resource_ttl_seconds: u64,
    resource_wait_seconds: u64,
    max_load_per_cpu: Option<f64>,
    managed_cache: Option<&ManagedGateCache>,
) -> String {
    let mut definition = serde_json::json!({
        "name": name,
        "command": command,
        "cost": cost,
        "triggers": triggers,
        "cache": cache,
        "timeout_seconds": timeout_seconds,
        "resources": resources,
        "resource_ttl_seconds": resource_ttl_seconds,
        "resource_wait_seconds": resource_wait_seconds,
        "managed_cache": managed_cache,
    });
    // Present only when set, so every gate that does not opt in keeps the
    // definition hash (and therefore the cached verdicts) it had before.
    if let Some(max) = max_load_per_cpu {
        definition["max_load_per_cpu"] = serde_json::json!(max);
    }
    let bytes =
        serde_json::to_vec(&definition).expect("gate definition contains only serializable values");
    format!("{:x}", Sha256::digest(bytes))
}

fn validate_managed_cache(cache: &ManagedGateCache) -> Result<(), String> {
    if cache.key.is_empty()
        || cache.key.len() > 64
        || !cache
            .key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        || cache.key == "."
        || cache.key == ".."
    {
        return Err("managed_cache.key must be 1-64 ASCII letters, digits, '.', '_' or '-'".into());
    }
    if cache.max_bytes == 0 {
        return Err("managed_cache.max_bytes must be positive".into());
    }
    Ok(())
}

/// Why a gate was selected: the first changed file that triggered it
/// (`None` for always-run gates). Powers `--why`.
#[derive(Debug, serde::Serialize)]
pub struct Selection<'g> {
    #[serde(serialize_with = "gate_name")]
    pub gate: &'g Gate,
    pub triggered_by: Option<String>,
    #[serde(skip)]
    owner_paths: Vec<String>,
}

fn gate_name<S: serde::Serializer>(gate: &&Gate, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&gate.name)
}

/// Deterministic affected-gate selection for a set of changed files.
pub fn select_gates<'g>(gates: &'g [Gate], changed: &[String]) -> Vec<Selection<'g>> {
    let mut selections = Vec::new();
    for gate in gates {
        if gate.explicit_only {
            continue;
        }
        if gate.matcher.is_none() {
            selections.push(Selection {
                gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            });
            continue;
        }
        let owner_paths = changed
            .iter()
            .filter(|path| gate.matches(path))
            .cloned()
            .collect::<Vec<_>>();
        if let Some(hit) = owner_paths.first() {
            selections.push(Selection {
                gate,
                triggered_by: Some(hit.clone()),
                owner_paths,
            });
        }
    }
    selections
}

/// Outcome of running (or cache-resolving) one gate.
#[derive(Debug, serde::Serialize)]
pub struct GateRunOutcome {
    pub gate: String,
    /// Stored result row that produced or was reused for this outcome.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<i64>,
    /// Full Git tree object id proven by this result.
    pub tree_hash: String,
    /// Digest of the command, triggers, cache policy, and resource profile.
    pub definition_hash: String,
    /// Execution profile that governs whether this result can be reused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_provenance: Option<crate::GateCacheProvenance>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_lease: Option<GateResourceProvenance>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub managed_cache: Option<ManagedGateCacheProvenance>,
    /// The disposable broker database the command's children resolved; absent
    /// for a cache hit or a run refused before the command was prepared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub broker_database: Option<crate::GateBrokerDatabase>,
    pub status: GateStatus,
    pub failure_class: Option<GateFailureClass>,
    pub cached: bool,
    pub exit_code: Option<i64>,
    pub duration_ms: Option<i64>,
    /// Time spent waiting for host-load admission, owner locks, host resources,
    /// and cache preparation.
    pub wait_duration_ms: Option<i64>,
    /// Time from command spawn until the first stdout/stderr byte appeared.
    pub first_output_ms: Option<i64>,
    /// Total stdout/stderr bytes observed, including bytes omitted from the bounded log.
    pub output_bytes: Option<i64>,
    pub log_path: Option<String>,
    /// Machine load and free disk around this execution; all `null` for a
    /// cache hit or a result recorded before the command stage.
    #[serde(flatten)]
    pub environment: GateEnvironment,
    /// The broker itself observed that this gate could not judge the change.
    /// Serialized only when true. See [`GateRunOutcome::is_host_fault`].
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub host_fault: bool,
    /// A completed vitest failure whose log also contains environment text.
    /// The stored row is never reused, and a rerun may differ. Serialized only
    /// when true.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub environment_text_test_failure: bool,
}

impl GateRunOutcome {
    /// Whether the *host*, not the change, stopped this gate from producing a
    /// verdict -- the only failures a submission may defer instead of reject.
    ///
    /// This is deliberately narrower than `failure_class`. That class is partly
    /// inferred from the command's own log, which is the change's test output:
    /// a deleted script reported as "command not found" is classified
    /// `Environment`, while timeout classification requires the broker's
    /// explicit deadline flag or the conventional exit code 124. Arbitrary
    /// test output such as "request timed out" is not enough. Deferring on the
    /// class would let a change be deferred forever, with the agent told to
    /// resubmit unchanged code. The flag is set only where the broker observed
    /// the fault itself: host resources were refused, the command never
    /// started (disk headroom, spawn failure, an invalidated broker database),
    /// the broker detected a host resource error or incomplete output capture,
    /// the command ran out of disk, or the broker's own deadline killed it for
    /// the first time on this tree. A second timeout on the same tree is a
    /// verdict, so a change that hangs is still rejected.
    pub fn is_host_fault(&self) -> bool {
        self.host_fault && self.status != GateStatus::Pass
    }
}

/// Whether the broker, rather than the command's output, shows that a gate run
/// could not judge the change. The command's log is consulted only for storage
/// exhaustion, which no test output plausibly fakes and which the broker
/// already treats as never a verdict (#222). Incomplete output capture is also
/// a broker-observed condition: a successful exit cannot be trusted when
/// descendants kept the output pipes open past the drain deadline.
fn observed_host_fault(
    status: &Result<GateCommandOutcome, std::io::Error>,
    log_path: &Path,
) -> bool {
    match status {
        Err(_) => true,
        Ok(outcome)
            if outcome.resource_error.is_some()
                || outcome.capture_error.is_some()
                || outcome.timed_out =>
        {
            true
        }
        Ok(outcome) if outcome.exit_code.is_some_and(|code| code != 0) => {
            log_contains_any(log_path, &["no space left on device"])
        }
        Ok(_) => false,
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ManagedGateCacheProvenance {
    pub key: String,
    pub max_bytes: u64,
    pub bytes_before: u64,
    pub bytes_after: Option<u64>,
    pub inodes_before: u64,
    pub inodes_after: Option<u64>,
    pub rotated_before_run: bool,
    /// Files of the tree under test whose mtime the broker advanced before
    /// the command ran, so Cargo rebuilds workspace members from this tree
    /// instead of reusing another worktree's artifacts (issue #391).
    pub sources_refreshed: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct GateResourceProvenance {
    pub lease_id: String,
    pub generation: u64,
    pub expires_at: i64,
    pub allocations: Vec<crate::HostResourceAllocation>,
}

/// One ref update received from Git's `pre-push` hook protocol.
#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct PrePushUpdate {
    pub local_ref: String,
    pub local_sha: String,
    pub remote_ref: String,
    pub remote_sha: String,
}

/// Reviewed, read-only interpretation of a `pre-push` hook invocation.
#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct PrePushPlan {
    pub remote: String,
    pub pushed_sha: Option<String>,
    pub updates: Vec<PrePushUpdate>,
}

/// Result of the opt-in repository-owned pre-push adapter.
#[derive(Debug, serde::Serialize)]
pub struct PrePushReport {
    pub plan: PrePushPlan,
    pub gate_outcomes: Vec<GateRunOutcome>,
}

#[derive(Debug, thiserror::Error)]
pub enum PrePushValidationError {
    #[error(transparent)]
    Git(#[from] crate::GitError),
    #[error(
        "pre-push received no ref updates on stdin; invoke this command from a Git pre-push hook"
    )]
    NoUpdates,
    #[error(
        "invalid pre-push update on line {line}; expected <local-ref> <local-sha> <remote-ref> <remote-sha>"
    )]
    MalformedUpdate { line: usize },
    #[error("pre-push cannot prove multiple different local tips in one checkout: {shas}")]
    MultipleTips { shas: String },
    #[error(
        "pre-push local tip {pushed_sha} is not this checkout's HEAD {head_sha}; run validation from a clean worktree checked out at the pushed tip"
    )]
    TipNotHead {
        pushed_sha: String,
        head_sha: String,
    },
    #[error(
        "pre-push requires a clean checkout so evidence matches the pushed commit; dirty paths: {paths}"
    )]
    DirtyCheckout { paths: String },
}

/// Parse Git's pre-push stdin and prove that a single clean checkout can
/// truthfully validate every non-deletion update. Deletion-only pushes need no
/// content validation and therefore produce a plan without `pushed_sha`.
pub fn plan_pre_push(
    checkout: &GitRepo,
    remote: &str,
    input: &str,
) -> Result<PrePushPlan, PrePushValidationError> {
    let mut updates = Vec::new();
    for (index, line) in input.lines().enumerate() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.len() != 4 {
            return Err(PrePushValidationError::MalformedUpdate { line: index + 1 });
        }
        updates.push(PrePushUpdate {
            local_ref: fields[0].to_string(),
            local_sha: fields[1].to_string(),
            remote_ref: fields[2].to_string(),
            remote_sha: fields[3].to_string(),
        });
    }
    if updates.is_empty() {
        return Err(PrePushValidationError::NoUpdates);
    }
    updates.sort_by(|left, right| {
        left.local_ref
            .cmp(&right.local_ref)
            .then(left.remote_ref.cmp(&right.remote_ref))
            .then(left.local_sha.cmp(&right.local_sha))
    });

    let pushed_shas: BTreeSet<_> = updates
        .iter()
        .filter(|update| !update.local_sha.chars().all(|character| character == '0'))
        .map(|update| update.local_sha.clone())
        .collect();
    let pushed_sha = match pushed_shas.len() {
        0 => None,
        1 => pushed_shas.into_iter().next(),
        _ => {
            return Err(PrePushValidationError::MultipleTips {
                shas: pushed_shas.into_iter().collect::<Vec<_>>().join(", "),
            });
        }
    };
    if let Some(pushed_sha) = &pushed_sha {
        let head_sha = checkout.head_commit()?;
        if pushed_sha != &head_sha {
            return Err(PrePushValidationError::TipNotHead {
                pushed_sha: pushed_sha.clone(),
                head_sha,
            });
        }
        let dirty = checkout.dirty_paths()?;
        if !dirty.is_empty() {
            return Err(PrePushValidationError::DirtyCheckout {
                paths: dirty.into_iter().take(10).collect::<Vec<_>>().join(", "),
            });
        }
    }

    Ok(PrePushPlan {
        remote: remote.to_string(),
        pushed_sha,
        updates,
    })
}

/// Sink for human-readable gate progress. Production uses stderr; tests can
/// inject a collector without changing child stdout/stderr capture.
pub trait GateProgressSink: Send + Sync {
    /// An early verification observes the current candidate while it runs.
    /// Normal gate invocations use the default and are never interrupted here.
    fn early_verification_cancelled(&self) -> Option<bool> {
        None
    }

    fn report(&self, line: &str);
}

struct StderrGateProgressSink;

impl GateProgressSink for StderrGateProgressSink {
    fn report(&self, line: &str) {
        eprintln!("{line}");
        crate::operations::emit_operation_progress(line);
    }
}

/// The stderr sink, also recording each line as the submit's last progress so
/// `broker status` can show what a running submit last did.
struct SubmitGateProgressSink<'a> {
    progress: &'a crate::submit_progress::SubmitProgress,
}

impl GateProgressSink for SubmitGateProgressSink<'_> {
    fn report(&self, line: &str) {
        StderrGateProgressSink.report(line);
        self.progress.progress(line, true);
    }
}

pub(crate) struct GateExecutionContext<'a> {
    pub cache_policy: CachePolicy,
    pub comparison_base: Option<&'a str>,
    pub progress: &'a dyn GateProgressSink,
}

/// Storage locations captured by the owning Broker handle. Standalone gate
/// APIs leave these unset and retain their existing environment-based
/// defaults; Broker-backed runs pass the exact paths captured at open time.
#[derive(Debug, Clone, Default)]
pub(crate) enum GateStorageLocations {
    /// Standalone gate APIs retain their process-environment defaults.
    #[default]
    Defaults,
    /// Broker-backed runs use the paths captured when that Broker opened.
    /// A captured `None` remains unavailable; it must not silently resolve a
    /// later, possibly different process-environment value.
    Captured {
        host_resource_db_path: Option<PathBuf>,
        host_cache_dir: Option<PathBuf>,
    },
}

impl GateStorageLocations {
    pub(crate) fn resource_db_path(&self) -> Result<PathBuf, String> {
        match self {
            Self::Defaults => {
                crate::default_host_resource_db_path().map_err(|error| error.to_string())
            }
            Self::Captured {
                host_resource_db_path: Some(path),
                ..
            } => Ok(path.clone()),
            Self::Captured {
                host_resource_db_path: None,
                ..
            } => Err("the broker's captured host resource database path is unavailable".into()),
        }
    }

    pub(crate) fn cache_dir(&self) -> Option<PathBuf> {
        match self {
            Self::Defaults => crate::host_state::default_host_cache_dir(),
            Self::Captured { host_cache_dir, .. } => host_cache_dir.clone(),
        }
    }

    /// The directory managed gate caches go under (`<dir>/gates/<repository
    /// key>/<cache key>`): the host cache, or the adopted storage root
    /// `<host state>/storage.toml` `[placement] gate_caches = "storage"`
    /// names, while it qualifies. A missing or unqualified root falls back to
    /// the host cache (counted by reason). A cache left in the other location
    /// is never reused: it is only a cache, and the storage worker evicts the
    /// host one once it is unleased.
    pub(crate) fn gate_cache_dir(&self) -> Option<PathBuf> {
        let host_cache = self.cache_dir()?;
        let host_state = match self {
            Self::Defaults => crate::host_state::default_host_state_dir(),
            Self::Captured {
                host_resource_db_path,
                ..
            } => host_resource_db_path
                .as_deref()
                .and_then(Path::parent)
                .map(Path::to_path_buf),
        };
        if let Some(host_state) = host_state {
            use crate::storage_ledger::placement;
            if let Some(root) =
                placement::resolve(&host_state, placement::Data::GateCaches).storage_root
            {
                return Some(root);
            }
        }
        Some(host_cache)
    }
}

/// Per-run host sampling and progress dependencies. Tests inject deterministic
/// load readings; production uses the system load sampler.
struct GateRuntimeContext<'a> {
    progress: &'a dyn GateProgressSink,
    admission_host: &'a dyn crate::gate_admission::AdmissionHost,
    deadline: Option<Instant>,
    comparison_base: Option<&'a str>,
    storage: GateStorageLocations,
    /// The checkout is a submit verification slot the broker just
    /// materialized and nothing has written to yet, so its tree may be hashed
    /// with [`GitRepo::working_tree_hash_observation_for_fresh_checkout`].
    fresh_checkout: bool,
    /// The verification slot holding `checkout`, when a gate may hand it back
    /// while it waits for admission (submit verification only).
    slot_handoff: Option<&'a dyn VerificationSlotHandoff>,
}

/// A verification slot a gate run gives back while it waits for admission
/// (host load, owner locks, host resources) and takes again before it
/// executes.
///
/// A submit holds one of a few verification slots. Waiting for a build cache
/// inside one let a single long build fill every slot with submits that were
/// only queued, and every other submit, including ones needing no such
/// resource, then waited for a slot with no bound. With a handoff, a slot
/// holder never blocks on admission: a contended gate releases its slot, waits
/// with no slot, and re-acquires one only once it holds everything it needs,
/// so every slot holder is materializing or executing and each slot frees
/// within a gate timeout. Nothing that waits for a slot is waited on by a slot
/// holder, so the order cannot deadlock.
pub(crate) trait VerificationSlotHandoff {
    /// Give the slot back. Its checkout belongs to whoever takes it next;
    /// `store` records it in the trash when it is moved there.
    fn release(&self, store: &BrokerStore);
    /// Take a slot again, ahead of new arrivals, and materialize the same
    /// commit in it, calling `keepalive` while waiting so held leases can be
    /// renewed. `Ok(None)` when no slot freed within the handoff's bound
    /// ([`SLOT_WAIT_WHILE_HOLDING_ADMISSION`] in production): the gate then
    /// gives back what it holds and queues for it again.
    fn reacquire(
        &self,
        keepalive: &mut dyn FnMut(),
    ) -> Result<Option<GitRepo>, crate::broker::BrokerOpError>;
    /// How many times one gate may hand its resources back and queue again
    /// after a slot wait reached its bound, before it is deferred.
    fn requeue_limit(&self) -> u32 {
        MAX_SLOT_WAIT_REQUEUES
    }
}

/// How many times a gate re-queues for its resources after finding no slot
/// within [`SLOT_WAIT_WHILE_HOLDING_ADMISSION`] before it is deferred (before
/// it starts, retryable, with no verdict), as an exhausted resource wait is.
/// Without a cap a steady stream of long gates could keep a submit cycling
/// between the resource queue and the slot pool for ever.
pub(crate) const MAX_SLOT_WAIT_REQUEUES: u32 = 2;

/// How long a gate holding its host resources and owner locks waits for a
/// verification slot before it gives them back and queues for them again.
///
/// Re-acquirers take freed slots ahead of new arrivals, and every slot holder
/// is materializing or executing, so a slot usually frees within one gate
/// run. While it waits, though, the gate holds an exclusive cache lease and
/// host build units that other gates could be using; past this bound it hands
/// them on (FIFO, through the resource queue) rather than sit on them for as
/// long as four other gates take to run.
pub(crate) const SLOT_WAIT_WHILE_HOLDING_ADMISSION: Duration = Duration::from_secs(300);

pub(crate) fn heartbeat_interval() -> Duration {
    let seconds = std::env::var("AETHYME_GATE_HEARTBEAT_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|seconds| *seconds > 0)
        .unwrap_or(30);
    Duration::from_secs(seconds)
}

/// Directory holding pidfiles for in-flight gate runs, enabling
/// cross-process cancellation without a daemon. One file per running
/// gate: `<session>-<gate>.pid` containing
/// `<pgid> <tree_hash> <pid> <start_time>`. Readers need only the first two
/// fields, so older pidfiles (`<pgid> <tree_hash>`) still parse.
pub(crate) fn running_dir(main_root: &Path) -> PathBuf {
    main_root.join(".aethyme/run/gates")
}

/// The host resource lease a gate holds for as long as it uses its managed
/// cache. `gc` names the same lease to prove no gate is using an entry before
/// removing it, so the two must never spell it differently (#295).
pub(crate) fn managed_cache_lease_name(repository: &str, key: &str) -> String {
    format!("aethyme-gate-cache:{repository}:{key}")
}

/// Gates running right now on behalf of `session_id`, by name, from their
/// `<session>-<gate>.pid` files. A pidfile that cannot be read counts as
/// running: a finish must not release leases a gate may still rely on (#358).
pub(crate) fn running_session_gates(main_root: &Path, session_id: i64) -> Vec<String> {
    let prefix = format!("{session_id}-");
    let mut running = Vec::new();
    let Ok(entries) = std::fs::read_dir(running_dir(main_root)) else {
        return running;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(gate) = name
            .strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix(".pid"))
        else {
            continue;
        };
        let live = std::fs::read_to_string(entry.path())
            .ok()
            .and_then(|content| GatePidRecord::parse(&content))
            .is_none_or(|record| record.names_running_process());
        if live {
            running.push(gate.to_string());
        }
    }
    running.sort();
    running
}

/// Checked session-scoped gate evidence for guarded task retirement. An
/// unreadable, replaced, malformed or incomplete witness set is unknown, never
/// proof of inactivity. Signal zero probes process groups without signalling
/// their members, including children whose original group leader has exited.
/// Empty means no session PID witness was found under a stable path; callers
/// must also hold the session operation fence and check artifact producers,
/// coordinated operations, preparation state and direct process use.
pub(crate) fn checked_running_session_gates_until(
    main_root: &Path,
    session_id: i64,
    expired: impl FnMut() -> bool,
    entry_budget: usize,
) -> Option<Vec<String>> {
    if session_id <= 0 {
        return None;
    }
    checked_session_gate_inventory_until(main_root, expired, entry_budget, |session| {
        session == session_id
    })?
    .session(session_id)
}

/// The same checked evidence as [`checked_running_session_gates_until`], for
/// every session at once: one read of the run directory under one stable
/// directory version. A session whose own records are malformed, unreadable
/// or unverifiable is unknown on its own; a directory that changed, could not
/// be read, or held a name that is not UTF-8 makes the whole inventory
/// unknown (`None`).
pub(crate) fn checked_session_gate_inventory_all_until(
    main_root: &Path,
    expired: impl FnMut() -> bool,
    entry_budget: usize,
) -> Option<CheckedSessionGates> {
    checked_session_gate_inventory_until(main_root, expired, entry_budget, |_| true)
}

/// Checked running gates per session, from one read of the run directory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CheckedSessionGates {
    /// Sessions with at least one pidfile read; `None` is unknown.
    sessions: std::collections::BTreeMap<i64, Option<Vec<String>>>,
}

impl CheckedSessionGates {
    /// The gates running for `session_id`: empty when it has no pidfile,
    /// `None` when its records could not be verified.
    pub(crate) fn session(&self, session_id: i64) -> Option<Vec<String>> {
        if session_id <= 0 {
            return None;
        }
        match self.sessions.get(&session_id) {
            None => Some(Vec::new()),
            Some(gates) => gates.clone(),
        }
    }
}

fn checked_session_gate_inventory_until(
    main_root: &Path,
    mut expired: impl FnMut() -> bool,
    entry_budget: usize,
    wanted: impl Fn(i64) -> bool,
) -> Option<CheckedSessionGates> {
    if expired() {
        return None;
    }
    let mut directories = Vec::new();
    for path in [
        main_root.to_path_buf(),
        main_root.join(".aethyme"),
        main_root.join(".aethyme/run"),
        running_dir(main_root),
    ] {
        if expired() {
            return None;
        }
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                directories.push((path, metadata));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && path != main_root => {
                // A missing child beneath an exchanged parent is unknown.
                // Recheck every observed ancestor and the absent leaf rather
                // than treating a transient lookup failure as an empty set.
                for (parent, before) in &directories {
                    if expired() {
                        return None;
                    }
                    let after = std::fs::symlink_metadata(parent).ok()?;
                    if !same_gate_directory_version(before, &after) {
                        return None;
                    }
                }
                if !matches!(std::fs::symlink_metadata(&path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
                {
                    return None;
                }
                return (!expired()).then(CheckedSessionGates::default);
            }
            _ => return None,
        }
    }
    let run_dir = running_dir(main_root);
    let entries = std::fs::read_dir(&run_dir).ok()?;
    let mut inventory = CheckedSessionGates::default();
    for (seen, entry) in entries.enumerate() {
        if expired() || seen >= entry_budget {
            return None;
        }
        let entry = entry.ok()?;
        let name = entry.file_name();
        let name = name.to_str()?;
        let Some((session, gate)) = name
            .strip_suffix(".pid")
            .and_then(|stem| stem.split_once('-'))
        else {
            continue;
        };
        // Only a positive decimal session id is a session pidfile, exactly
        // as the `<session>-` prefix match of a single-session read.
        let Some(session) = (!session.starts_with('0')
            && session.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| session.parse::<i64>().ok())
        .flatten()
        .filter(|session| *session > 0) else {
            continue;
        };
        if !wanted(session) {
            continue;
        }
        let slot = inventory
            .sessions
            .entry(session)
            .or_insert_with(|| Some(Vec::new()));
        if gate.is_empty() {
            *slot = None;
            continue;
        }
        let record = match read_gate_pidfile_with_parser_until(
            &entry.path(),
            &mut expired,
            parse_checked_gate_pid_record,
        ) {
            Ok(Some(record)) => record,
            Ok(None) | Err(()) => {
                if expired() {
                    return None;
                }
                *slot = None;
                continue;
            }
        };
        match checked_gate_record_active(&record) {
            Some(true) => {
                if let Some(running) = slot.as_mut() {
                    running.push(gate.to_string());
                }
            }
            Some(false) => {}
            None => *slot = None,
        }
    }
    // Recheck the complete path version, including ancestors, so a transient
    // redirection or newly inserted registry entry invalidates the inventory.
    for (path, before) in &directories {
        if expired() {
            return None;
        }
        let after = std::fs::symlink_metadata(path).ok()?;
        if !same_gate_directory_version(before, &after) {
            return None;
        }
    }
    for running in inventory.sessions.values_mut().flatten() {
        running.sort();
    }
    (!expired()).then_some(inventory)
}

fn same_gate_directory_identity(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    if !left.is_dir() || !right.is_dir() || right.file_type().is_symlink() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        left.dev() == right.dev() && left.ino() == right.ino()
    }
    #[cfg(not(unix))]
    {
        false
    }
}

fn same_gate_directory_version(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    if !same_gate_directory_identity(left, right) {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        left.mtime() == right.mtime()
            && left.mtime_nsec() == right.mtime_nsec()
            && left.ctime() == right.ctime()
            && left.ctime_nsec() == right.ctime_nsec()
    }
    #[cfg(not(unix))]
    {
        false
    }
}

fn parse_checked_gate_pid_record(content: &str) -> Option<GatePidRecord> {
    let fields = content.split_whitespace().take(7).collect::<Vec<_>>();
    if !matches!(fields.len(), 2..=6) {
        return None;
    }
    if let Some(checkout) = fields.get(5)
        && *checkout != "-"
        && decode_gate_checkout(checkout).is_none()
    {
        return None;
    }
    let record = GatePidRecord::parse(content)?;
    if record.pgid <= 1 {
        return None;
    }
    if let Some(pid) = fields.get(2)
        && *pid != "-"
        && pid.parse::<i32>().ok().is_none_or(|pid| pid <= 1)
    {
        return None;
    }
    if let Some(start) = fields.get(3)
        && *start != "-"
        && start.parse::<u64>().is_err()
    {
        return None;
    }
    Some(record)
}

fn checked_gate_record_active(record: &GatePidRecord) -> Option<bool> {
    if record.pgid <= 1 || record.pid.is_some_and(|pid| pid <= 1) {
        return None;
    }
    #[cfg(unix)]
    {
        // SAFETY: signal zero observes the strictly positive recorded group
        // without sending a signal or changing any process state.
        let status = unsafe { libc::killpg(record.pgid, 0) };
        if status == 0 {
            return Some(true);
        }
        match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::EPERM) => return Some(true),
            Some(libc::ESRCH) => {}
            _ => return None,
        }
        if let Some(pid) = record.pid {
            if let Some(start) = process_start_time(pid) {
                return Some(record.start.is_none_or(|recorded| recorded == start));
            }
            // A missing start-time observation may reflect an observation
            // failure. Only ESRCH independently proves the leader is absent.
            // SAFETY: signal zero only probes the positive parsed leader PID.
            if unsafe { libc::kill(pid, 0) } == 0 {
                return None;
            }
            return match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::ESRCH) => Some(false),
                _ => None,
            };
        }
        Some(false)
    }
    #[cfg(not(unix))]
    {
        let _record = record;
        None
    }
}

/// Evidence that a gate of the repository rooted at `main_root` is running
/// right now, one human-readable line per witness. Empty means none was found.
///
/// Two independent witnesses, because neither covers every run: a pidfile is
/// written only for a gate run on behalf of a session, while owner locks are
/// held by every run for its whole duration. Whatever cannot be read counts as
/// evidence -- this answers "may I delete a cache a gate could be writing
/// into?", and on 2026-09-26 a blanket delete that guessed wrong broke a live
/// gate (#295).
pub(crate) fn running_gate_evidence(main_root: &Path) -> Vec<String> {
    running_gate_evidence_until(main_root, || false, None)
        .expect("unbounded gate evidence scan completes")
}

/// Read the gate witnesses without allowing a health inventory to spend its
/// whole deadline walking an unexpectedly large run directory. An incomplete
/// result is unknown: callers must not use it to authorize cache removal.
pub(crate) fn running_gate_evidence_until(
    main_root: &Path,
    expired: impl FnMut() -> bool,
    entry_budget: Option<usize>,
) -> Option<Vec<String>> {
    running_gate_witnesses_until(main_root, expired, entry_budget).map(|witnesses| {
        witnesses
            .into_iter()
            .map(|witness| witness.evidence)
            .collect()
    })
}

/// Where a running-gate witness says its gate runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GateWitnessCheckout {
    /// The canonical checkout the gate command runs in, as a current record
    /// written by this or a later binary states it.
    Recorded(PathBuf),
    /// Nothing positively identifies where the gate runs: a record written
    /// by an older binary, an unreadable or malformed one, an owner lock
    /// whose holder line is incomplete or names a process that is no longer
    /// running, or a directory that could not be read at all.
    Unknown,
}

/// One witness of [`running_gate_evidence`], with what it says about the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunningGateWitness {
    /// The human-readable evidence line `running_gate_evidence` reports.
    pub(crate) evidence: String,
    /// The session the witness names: the `<session>` of a
    /// `<session>-<gate>.pid` pidfile, or the `s<session>` worker of an owner
    /// lock's holder line. An owner-lock holder line can be stale, so this
    /// only ever adds reasons to keep, never removes one.
    pub(crate) session_id: Option<i64>,
    pub(crate) checkout: GateWitnessCheckout,
}

impl RunningGateWitness {
    fn unknown(evidence: String) -> Self {
        Self {
            evidence,
            session_id: None,
            checkout: GateWitnessCheckout::Unknown,
        }
    }
}

/// The structured form of [`running_gate_evidence_until`]: the same scan, the
/// same witnesses, each with the session and checkout it names, so a caller
/// asking about one checkout can set aside gates positively identified as
/// running somewhere else. Every witness the plain scan reports is here.
pub(crate) fn running_gate_witnesses_until(
    main_root: &Path,
    mut expired: impl FnMut() -> bool,
    entry_budget: Option<usize>,
) -> Option<Vec<RunningGateWitness>> {
    fn confirmed_absent_until(path: &Path, expired: &mut impl FnMut() -> bool) -> Option<bool> {
        if expired() {
            return None;
        }
        let absent = matches!(
            std::fs::symlink_metadata(path),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        );
        (!expired()).then_some(absent)
    }

    let run_dir = running_dir(main_root);
    let mut witnesses = Vec::new();
    let mut entries_seen = 0_usize;
    if expired() {
        return None;
    }
    let run_entries = std::fs::read_dir(&run_dir);
    if expired() {
        return None;
    }
    match run_entries {
        Ok(entries) => {
            for entry in entries {
                if expired() || entry_budget.is_some_and(|budget| entries_seen >= budget) {
                    return None;
                }
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(_) if entry_budget.is_some() => return None,
                    Err(error) => {
                        witnesses.push(RunningGateWitness::unknown(format!(
                            "gate run directory entry cannot be read: {error}"
                        )));
                        continue;
                    }
                };
                entries_seen = entries_seen.saturating_add(1);
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.ends_with(".pid") {
                    continue;
                }
                let record = match read_gate_pidfile_until(&path, &mut expired) {
                    Ok(record) => record,
                    Err(()) if entry_budget.is_some() => return None,
                    Err(()) => {
                        witnesses.push(RunningGateWitness::unknown(format!(
                            "gate pidfile {name} is unreadable"
                        )));
                        continue;
                    }
                };
                let Some(record) = record else {
                    witnesses.push(RunningGateWitness::unknown(format!(
                        "gate pidfile {name} is unreadable"
                    )));
                    continue;
                };
                let pid = record.pid.unwrap_or(record.pgid);
                if record.names_running_process() {
                    witnesses.push(RunningGateWitness {
                        evidence: format!("gate pidfile {name} names running process {pid}"),
                        session_id: gate_pidfile_session(&name),
                        checkout: record
                            .checkout
                            .map_or(GateWitnessCheckout::Unknown, GateWitnessCheckout::Recorded),
                    });
                }
                if expired() {
                    return None;
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match confirmed_absent_until(&run_dir, &mut expired) {
                Some(true) => {}
                Some(false) if entry_budget.is_some() => return None,
                Some(false) => {
                    witnesses.push(RunningGateWitness::unknown(format!(
                        "gate run directory cannot be read: {error}"
                    )));
                }
                None => return None,
            }
        }
        Err(_) if entry_budget.is_some() => return None,
        Err(error) => witnesses.push(RunningGateWitness::unknown(format!(
            "gate run directory cannot be read: {error}"
        ))),
    }
    let owners_dir = run_dir.join("owners");
    if expired() {
        return None;
    }
    let owner_entries = std::fs::read_dir(&owners_dir);
    if expired() {
        return None;
    }
    match owner_entries {
        Ok(entries) => {
            for entry in entries {
                if expired() || entry_budget.is_some_and(|budget| entries_seen >= budget) {
                    return None;
                }
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(_) if entry_budget.is_some() => return None,
                    Err(error) => {
                        witnesses.push(RunningGateWitness::unknown(format!(
                            "gate owner directory entry cannot be read: {error}"
                        )));
                        continue;
                    }
                };
                entries_seen = entries_seen.saturating_add(1);
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.ends_with(".lock") {
                    continue;
                }
                if expired() {
                    return None;
                }
                let file = match open_gate_owner_lock_probe(&entry.path()) {
                    Ok(file) => file,
                    Err(error) => {
                        witnesses.push(RunningGateWitness::unknown(format!(
                            "gate owner lock {name} cannot be opened: {error}"
                        )));
                        continue;
                    }
                };
                match file.try_lock() {
                    // Released at once: a probe, not a claim.
                    Ok(()) => {
                        // Dropping the file also releases it; report a failed unlock
                        // rather than discard it.
                        crate::warn_unrecorded("release a gate owner lock probe", file.unlock());
                    }
                    Err(std::fs::TryLockError::WouldBlock) => {
                        let holder = read_gate_owner_holder(&file);
                        witnesses.push(RunningGateWitness {
                            evidence: format!("gate owner lock {name} is held by a running gate"),
                            session_id: holder.as_deref().and_then(gate_owner_holder_session),
                            checkout: holder
                                .as_deref()
                                .and_then(verified_gate_owner_holder_checkout)
                                .map_or(
                                    GateWitnessCheckout::Unknown,
                                    GateWitnessCheckout::Recorded,
                                ),
                        });
                    }
                    Err(std::fs::TryLockError::Error(error)) => {
                        witnesses.push(RunningGateWitness::unknown(format!(
                            "gate owner lock {name} cannot be probed: {error}"
                        )));
                    }
                }
                if expired() {
                    return None;
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match confirmed_absent_until(&owners_dir, &mut expired) {
                Some(true) => {}
                Some(false) if entry_budget.is_some() => return None,
                Some(false) => {
                    witnesses.push(RunningGateWitness::unknown(format!(
                        "gate owner directory cannot be read: {error}"
                    )));
                }
                None => return None,
            }
        }
        Err(_) if entry_budget.is_some() => return None,
        Err(error) => witnesses.push(RunningGateWitness::unknown(format!(
            "gate owner directory cannot be read: {error}"
        ))),
    }
    witnesses.sort_by(|left, right| left.evidence.cmp(&right.evidence));
    (!expired()).then_some(witnesses)
}

/// The session a `<session>-<gate>.pid` file name names.
fn gate_pidfile_session(name: &str) -> Option<i64> {
    let (session, _) = name.split_once('-')?;
    session.parse::<i64>().ok().filter(|session| *session > 0)
}

/// The last token of every complete owner-lock holder line this binary
/// writes. A line without it was cut short mid-write (or comes from an older
/// binary) and names no checkout.
const GATE_OWNER_HOLDER_END: &str = "end";
const GATE_OWNER_HOLDER_READ_LIMIT_BYTES: u64 = 4 * 1024;

/// The holder line a gate writes into each owner lock it takes:
/// `<worker> since=<ms> pid=<pid> start=<start|-> checkout=<hex> end`.
///
/// Older readers use only the first token and `since=`, so the added fields
/// are invisible to them. `pid` and `start` name the broker process holding
/// the lock, which lets a reader tell a current line from one a crashed
/// holder left behind; `checkout` is the canonical checkout the gate runs in.
fn gate_owner_holder_record(worker_id: &str, since_ms: i64, checkout: Option<&Path>) -> String {
    let mut line = format!("{worker_id} since={since_ms}");
    if let Some(checkout) = checkout {
        let pid = std::process::id() as i32;
        let start = process_start_time(pid).map_or_else(|| "-".to_string(), |s| s.to_string());
        line.push_str(&format!(
            " pid={pid} start={start} checkout={} {GATE_OWNER_HOLDER_END}",
            encode_gate_checkout(checkout)
        ));
    }
    line
}

fn read_gate_owner_holder(file: &std::fs::File) -> Option<String> {
    let mut text = String::new();
    file.take(GATE_OWNER_HOLDER_READ_LIMIT_BYTES)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

/// The session an owner-lock holder line's `s<session>-<gate>` worker names.
fn gate_owner_holder_session(text: &str) -> Option<i64> {
    let worker = text.split_whitespace().next()?;
    let (session, _) = worker.strip_prefix('s')?.split_once('-')?;
    session.parse::<i64>().ok().filter(|session| *session > 0)
}

/// The checkout a held owner lock's holder line names, only when the line is
/// complete and its recorded holder process is still the one running under
/// that PID. A holder clears its line before releasing the lock, so a line
/// whose process is gone was left by a crash and may describe a different
/// run than the one now holding the lock: that is "owner unknown".
fn verified_gate_owner_holder_checkout(text: &str) -> Option<PathBuf> {
    let fields = text.split_whitespace().collect::<Vec<_>>();
    if fields.last() != Some(&GATE_OWNER_HOLDER_END) {
        return None;
    }
    let field = |key: &str| {
        fields
            .iter()
            .filter_map(|field| field.strip_prefix(key))
            .collect::<Vec<_>>()
    };
    let (pids, starts, checkouts) = (field("pid="), field("start="), field("checkout="));
    let ([pid], [start], [checkout]) = (pids.as_slice(), starts.as_slice(), checkouts.as_slice())
    else {
        return None;
    };
    let pid = pid.parse::<i32>().ok().filter(|pid| *pid > 1)?;
    let start = start.parse::<u64>().ok()?;
    let checkout = decode_gate_checkout(checkout)?;
    (process_start_time(pid)? == start).then_some(checkout)
}

const GATE_PIDFILE_READ_LIMIT_BYTES: usize = 64 * 1024;

fn same_gate_file_version(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    if !left.is_file()
        || !right.is_file()
        || left.len() != right.len()
        || left
            .modified()
            .ok()
            .zip(right.modified().ok())
            .is_none_or(|(left, right)| left != right)
    {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        left.dev() == right.dev()
            && left.ino() == right.ino()
            && left.ctime() == right.ctime()
            && left.ctime_nsec() == right.ctime_nsec()
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn open_gate_owner_lock_probe(path: &Path) -> std::io::Result<std::fs::File> {
    let before_path = std::fs::symlink_metadata(path)?;
    if before_path.file_type().is_symlink() || !before_path.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "owner lock is not a regular file",
        ));
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let opened = file.metadata()?;
    let after_path = std::fs::symlink_metadata(path)?;
    if !same_gate_file_version(&before_path, &opened)
        || !same_gate_file_version(&opened, &after_path)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "owner lock changed while it was opened",
        ));
    }
    Ok(file)
}

fn read_gate_pidfile_until(
    path: &Path,
    expired: &mut impl FnMut() -> bool,
) -> Result<Option<GatePidRecord>, ()> {
    read_gate_pidfile_with_parser_until(path, expired, GatePidRecord::parse)
}

fn read_gate_pidfile_with_parser_until(
    path: &Path,
    expired: &mut impl FnMut() -> bool,
    parse: fn(&str) -> Option<GatePidRecord>,
) -> Result<Option<GatePidRecord>, ()> {
    if expired() {
        return Err(());
    }
    let before_path = match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => metadata,
        _ => return Ok(None),
    };
    if before_path.len() > GATE_PIDFILE_READ_LIMIT_BYTES as u64 {
        return Ok(None);
    }
    let expected_len = usize::try_from(before_path.len()).map_err(|_| ())?;
    if expired() {
        return Err(());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(_) => return Ok(None),
    };
    let opened = file.metadata().map_err(|_| ())?;
    if !same_gate_file_version(&before_path, &opened) || expired() {
        return Err(());
    }
    let mut bytes = Vec::with_capacity(expected_len);
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        if expired() {
            return Err(());
        }
        let count = file.read(&mut buffer).map_err(|_| ())?;
        if count == 0 {
            break;
        }
        if bytes.len().saturating_add(count) > GATE_PIDFILE_READ_LIMIT_BYTES {
            return Ok(None);
        }
        bytes.extend_from_slice(&buffer[..count]);
    }
    let after_open = file.metadata().map_err(|_| ())?;
    let after_path = std::fs::symlink_metadata(path).map_err(|_| ())?;
    if expired()
        || !same_gate_file_version(&opened, &after_open)
        || !same_gate_file_version(&opened, &after_path)
        || bytes.len() as u64 != opened.len()
    {
        return Err(());
    }
    let content = std::str::from_utf8(&bytes).map_err(|_| ())?;
    Ok(parse(content))
}

/// What a gate pidfile says about the process group it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GatePidRecord {
    pub(crate) pgid: i32,
    pub(crate) tree: String,
    /// The group leader. Gates are spawned as their own group, so this is
    /// `pgid`; absent from pidfiles written before it was recorded.
    pub(crate) pid: Option<i32>,
    /// The leader's start time, in [`process_start_time`] units. It is what
    /// tells the recorded process apart from a later one that reused its PID.
    pub(crate) start: Option<u64>,
    /// The run id handed to the gate command as `AETHYME_GATE_RUN_ID`, so a
    /// labelled container can be matched to the run that started it (#287).
    /// Absent from pidfiles written before it was recorded.
    pub(crate) run: Option<String>,
    /// The canonical checkout the gate command runs in, so automatic checkout
    /// removal can tell a gate in another checkout from one in the checkout
    /// it is about to delete. Absent from pidfiles written before it was
    /// recorded, which therefore name no checkout ("owner unknown").
    pub(crate) checkout: Option<PathBuf>,
}

impl GatePidRecord {
    /// Whether the recorded leader is still running: same PID and, where the
    /// platform reports it, the same start time.
    pub(crate) fn names_running_process(&self) -> bool {
        let pid = self.pid.unwrap_or(self.pgid);
        match (self.start, process_start_time(pid)) {
            // A different process reusing the PID is not the gate.
            (Some(recorded), Some(live)) => recorded == live,
            (_, Some(_)) => true,
            // No start time on this platform: fall back to existence.
            (_, None) => {
                cfg!(not(any(target_os = "macos", target_os = "linux")))
                    && crate::broker::pid_alive(i64::from(pid))
            }
        }
    }

    fn render(&self) -> String {
        let field = |value: Option<String>| value.unwrap_or_else(|| "-".to_string());
        format!(
            "{} {} {} {} {} {}",
            self.pgid,
            self.tree,
            field(self.pid.map(|pid| pid.to_string())),
            field(self.start.map(|start| start.to_string())),
            field(self.run.clone()),
            field(self.checkout.as_deref().map(encode_gate_checkout)),
        )
    }

    pub(crate) fn parse(content: &str) -> Option<Self> {
        let mut parts = content.split_whitespace();
        let pgid = parts.next()?.parse().ok()?;
        let tree = parts.next()?.to_string();
        let pid = parts.next().and_then(|pid| pid.parse().ok());
        let start = parts.next().and_then(|start| start.parse().ok());
        let run = parts.next().filter(|run| *run != "-").map(str::to_string);
        // A sixth field that does not decode names no checkout: the record
        // is then "owner unknown", never attributed elsewhere.
        let checkout = parts.next().and_then(decode_gate_checkout);
        Some(Self {
            pgid,
            tree,
            pid,
            start,
            run,
            checkout,
        })
    }
}

/// A checkout path as one whitespace-free token: lowercase hex of its bytes.
/// Checkout paths may contain spaces, and both the pidfile and the owner-lock
/// holder line are split on whitespace by older readers.
pub(crate) fn encode_gate_checkout(path: &Path) -> String {
    #[cfg(unix)]
    let bytes = {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    };
    #[cfg(not(unix))]
    let bytes = path.to_string_lossy().as_bytes().to_vec();
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The absolute path [`encode_gate_checkout`] wrote, or `None` for anything
/// else (`-`, odd length, non-hex, a relative path).
pub(crate) fn decode_gate_checkout(token: &str) -> Option<PathBuf> {
    if token.is_empty()
        || !token.len().is_multiple_of(2)
        || !token.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    let mut bytes = Vec::with_capacity(token.len() / 2);
    for pair in token.as_bytes().chunks(2) {
        let pair = std::str::from_utf8(pair).ok()?;
        bytes.push(u8::from_str_radix(pair, 16).ok()?);
    }
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_vec(bytes))
    };
    #[cfg(not(unix))]
    let path = PathBuf::from(String::from_utf8(bytes).ok()?);
    path.is_absolute().then_some(path)
}

/// Why a recorded gate process group must not be signalled.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SignalRefusal {
    /// 0 is the caller's own group and 1 is init's; a negative value is not
    /// a group at all. None of them is a gate.
    ReservedGroup(i32),
    /// The pidfile predates start-time recording, so the PID's identity
    /// cannot be proven.
    UnrecordedStartTime,
    /// No live process has the recorded PID.
    ProcessGone,
    /// The PID was reused by a different process.
    StartTimeMismatch { recorded: u64, live: u64 },
}

/// The process group to signal for `record`, or why signalling it would be
/// unsafe. `live_start` is the current start time of the recorded leader.
///
/// A crash leaves a pidfile behind, and the kernel reuses PIDs; signalling a
/// stale pgid unchecked can terminate a stranger's process group.
fn signal_target(record: &GatePidRecord, live_start: Option<u64>) -> Result<i32, SignalRefusal> {
    if record.pgid <= 1 {
        return Err(SignalRefusal::ReservedGroup(record.pgid));
    }
    let recorded = record.start.ok_or(SignalRefusal::UnrecordedStartTime)?;
    let live = live_start.ok_or(SignalRefusal::ProcessGone)?;
    if live != recorded {
        return Err(SignalRefusal::StartTimeMismatch { recorded, live });
    }
    Ok(record.pgid)
}

/// When `pid` started, in milliseconds since the epoch, on platforms whose
/// start time is wall-clock (macOS). `None` elsewhere, or when the process
/// does not exist.
pub(crate) fn process_started_at_ms(pid: i32) -> Option<i64> {
    if cfg!(target_os = "macos") {
        process_start_time(pid).and_then(|micros| i64::try_from(micros / 1_000).ok())
    } else {
        None
    }
}

/// When `pid` started, as an opaque value comparable only on this host:
/// microseconds since the epoch on macOS, clock ticks since boot on Linux.
/// `None` when the process does not exist or the platform cannot say.
#[cfg(target_os = "macos")]
pub(crate) fn process_start_time(pid: i32) -> Option<u64> {
    if pid <= 0 {
        return None;
    }
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `info` is a writable buffer of exactly `size` bytes, and
    // proc_pidinfo writes at most `size` bytes into it.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // SAFETY: the buffer was zero-initialized and then fully written, and
    // proc_bsdinfo is plain integers and byte arrays, valid for any bits.
    let info = unsafe { info.assume_init() };
    Some(
        info.pbi_start_tvsec
            .saturating_mul(1_000_000)
            .saturating_add(info.pbi_start_tvusec),
    )
}

#[cfg(target_os = "linux")]
pub(crate) fn process_start_time(pid: i32) -> Option<u64> {
    if pid <= 0 {
        return None;
    }
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    linux_stat_start_time(&stat)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn process_start_time(_pid: i32) -> Option<u64> {
    None
}

/// Field 22 (`starttime`) of a `/proc/<pid>/stat` line. The command name in
/// field 2 is parenthesized and may itself contain spaces and parentheses, so
/// fields are counted from the last `)`.
#[cfg(any(target_os = "linux", test))]
fn linux_stat_start_time(stat: &str) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    // `rest` begins at field 3, so field 22 is the 20th entry.
    rest.split_whitespace().nth(19)?.parse().ok()
}

/// Write a gate pidfile in one rename, so a reader never sees a torn record.
///
/// Not fsynced, unlike [`crate::atomic_file::with_synced_temporary`]: a
/// pidfile describes processes that do not survive a host crash, so
/// durability buys nothing, and a full sync on the gate start path delays the
/// moment a run becomes cancellable.
fn write_gate_pidfile(path: &Path, record: &GatePidRecord) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("pidfile path has no parent: {}", path.display()),
        )
    })?;
    std::fs::create_dir_all(parent)?;
    let mut temporary = tempfile::Builder::new()
        .prefix(".gate-pid-")
        .tempfile_in(parent)?;
    temporary.write_all(record.render().as_bytes())?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Kill in-flight gate runs for `session_id` whose tree differs from
/// `current_tree` (issue #18): they test a superseded state. Records a
/// `cancelled` result for each. Returns the cancelled gate names.
///
/// A result that cannot be recorded is an error, not a silent skip: the run
/// was killed, and without the row nothing says why it has no outcome. The
/// pidfile is removed only after the row lands, so a retry retires it again.
pub fn cancel_obsolete_runs(
    store: &mut BrokerStore,
    main_root: &Path,
    session_id: i64,
    current_tree: &str,
) -> Result<Vec<String>, crate::BrokerError> {
    let dir = running_dir(main_root);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok(Vec::new());
    };
    let prefix = format!("{session_id}-");
    let mut cancelled = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        let Some(stem) = file_name.strip_suffix(".pid") else {
            continue;
        };
        let Some(gate_name) = stem.strip_prefix(&prefix) else {
            continue;
        };
        let Ok(content) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        let Some(record) = GatePidRecord::parse(&content) else {
            continue;
        };
        let tree = record.tree.as_str();
        if tree == current_tree {
            continue;
        }
        // Kill the whole process group (the runner spawns each gate in
        // its own group for exactly this purpose). killpg directly:
        // the external `kill` utility on Linux parses "-<pgid>" as an
        // option and silently does nothing. Only a group whose leader is
        // provably the recorded process is signalled; a refusal means the
        // run is already gone (or unprovable), so it is still retired below.
        let live_start = process_start_time(record.pid.unwrap_or(record.pgid));
        if let Ok(pgid) = signal_target(&record, live_start) {
            // SAFETY: killpg takes plain integers and has no memory-safety
            // preconditions; signal_target proved the group is the gate's.
            unsafe {
                libc::killpg(pgid, libc::SIGTERM);
            }
        }
        store.record_gate_result(&NewGateResult {
            gate_name: gate_name.to_string(),
            tree_hash: tree.to_string(),
            definition_hash: String::new(),
            status: GateStatus::Cancelled,
            failure_class: None,
            exit_code: None,
            duration_ms: None,
            wait_duration_ms: None,
            first_output_ms: None,
            output_bytes: None,
            log_path: None,
            session_id: Some(session_id),
        })?;
        // The cancellation is recorded; a pidfile that survives is retired
        // again by the next pass (its process is gone, so nothing is signalled).
        let _ = std::fs::remove_file(entry.path());
        cancelled.push(gate_name.to_string());
    }
    Ok(cancelled)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_affected_in(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    changed: &[String],
    session_id: Option<i64>,
    cache_policy: CachePolicy,
    storage: GateStorageLocations,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    let progress = StderrGateProgressSink;
    run_affected_with_progress_in(
        store,
        main_root,
        checkout,
        gates,
        changed,
        session_id,
        GateExecutionContext {
            cache_policy,
            comparison_base: None,
            progress: &progress,
        },
        storage,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_affected_for_submit_in(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    changed: &[String],
    comparison_base: &str,
    session_id: Option<i64>,
    cache_policy: CachePolicy,
    submit: Option<&crate::submit_progress::SubmitProgress>,
    storage: GateStorageLocations,
    slot_handoff: Option<&dyn VerificationSlotHandoff>,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    let submit_progress = submit.map(|progress| SubmitGateProgressSink { progress });
    let progress: &dyn GateProgressSink = match &submit_progress {
        Some(progress) => progress,
        None => &StderrGateProgressSink,
    };
    // The verification slot was materialized from the merge commit just
    // before, and only the disabled graph check (which reads nothing) ran
    // in it since.
    run_selections(
        store,
        main_root,
        checkout,
        select_gates(gates, changed),
        session_id,
        cache_policy,
        GateRuntimeContext {
            progress,
            admission_host: &crate::gate_admission::SystemAdmissionHost,
            deadline: None,
            comparison_base: Some(comparison_base),
            storage,
            fresh_checkout: true,
            slot_handoff,
        },
    )
}

/// Warm reusable verdicts for an exact checkout without recording a
/// submission. Early work never replaces or cancels a foreground run.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_early_verification(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    selections: Vec<Selection<'_>>,
    session_id: i64,
    comparison_base: &str,
    deadline: Instant,
    progress: &dyn GateProgressSink,
    storage: GateStorageLocations,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    run_selections(
        store,
        main_root,
        checkout,
        selections,
        Some(session_id),
        CachePolicy::Use,
        GateRuntimeContext {
            fresh_checkout: true,
            slot_handoff: None,
            progress,
            admission_host: &crate::gate_admission::SystemAdmissionHost,
            deadline: Some(deadline),
            comparison_base: Some(comparison_base),
            storage,
        },
    )
}

/// Test adapter using default storage locations and a finite allowance.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_affected_bounded(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    changed: &[String],
    allowance: Duration,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    run_affected_bounded_in(
        store,
        main_root,
        checkout,
        gates,
        changed,
        allowance,
        None,
        GateStorageLocations::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_affected_bounded_in(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    changed: &[String],
    allowance: Duration,
    comparison_base: Option<&str>,
    storage: GateStorageLocations,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    let progress = StderrGateProgressSink;
    run_selections(
        store,
        main_root,
        checkout,
        select_gates(gates, changed),
        None,
        CachePolicy::Bypass,
        GateRuntimeContext {
            fresh_checkout: false,
            slot_handoff: None,
            progress: &progress,
            admission_host: &crate::gate_admission::SystemAdmissionHost,
            deadline: Some(Instant::now() + allowance),
            comparison_base,
            storage,
        },
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_affected_with_progress_in(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    changed: &[String],
    session_id: Option<i64>,
    context: GateExecutionContext<'_>,
    storage: GateStorageLocations,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    let selections = select_gates(gates, changed);
    run_selections(
        store,
        main_root,
        checkout,
        selections,
        session_id,
        context.cache_policy,
        GateRuntimeContext {
            fresh_checkout: false,
            slot_handoff: None,
            progress: context.progress,
            admission_host: &crate::gate_admission::SystemAdmissionHost,
            deadline: None,
            comparison_base: context.comparison_base,
            storage,
        },
    )
}

pub(crate) fn run_all_in(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    session_id: Option<i64>,
    cache_policy: CachePolicy,
    storage: GateStorageLocations,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    let progress = StderrGateProgressSink;
    run_all_with_progress_in(
        store,
        main_root,
        checkout,
        gates,
        session_id,
        cache_policy,
        &progress,
        storage,
    )
}

/// Run every gate using the default storage paths and an injectable progress sink.
pub(crate) fn run_all_with_progress(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    session_id: Option<i64>,
    cache_policy: CachePolicy,
    progress: &dyn GateProgressSink,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    run_all_with_progress_in(
        store,
        main_root,
        checkout,
        gates,
        session_id,
        cache_policy,
        progress,
        GateStorageLocations::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_all_with_progress_in(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    session_id: Option<i64>,
    cache_policy: CachePolicy,
    progress: &dyn GateProgressSink,
    storage: GateStorageLocations,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    // Every gate, already cost-sorted by load_gates; `triggered_by` is
    // None because nothing was selected by a diff.
    let selections = gates
        .iter()
        .map(|gate| Selection {
            gate,
            triggered_by: None,
            owner_paths: Vec::new(),
        })
        .collect();
    run_selections(
        store,
        main_root,
        checkout,
        selections,
        session_id,
        cache_policy,
        GateRuntimeContext {
            fresh_checkout: false,
            slot_handoff: None,
            progress,
            admission_host: &crate::gate_admission::SystemAdmissionHost,
            deadline: None,
            comparison_base: None,
            storage,
        },
    )
}

/// Run one explicitly selected gate. Unlike affected selection, an exact
/// name is authoritative even when its path triggers do not match the diff.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_named(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    changed: &[String],
    name: &str,
    session_id: Option<i64>,
    cache_policy: CachePolicy,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    run_named_in(
        store,
        main_root,
        checkout,
        gates,
        changed,
        name,
        session_id,
        cache_policy,
        GateStorageLocations::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_named_in(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gates: &[Gate],
    changed: &[String],
    name: &str,
    session_id: Option<i64>,
    cache_policy: CachePolicy,
    storage: GateStorageLocations,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    let gate = gates.iter().find(|gate| gate.name == name).ok_or_else(|| {
        crate::broker::BrokerOpError::UnknownGate {
            name: name.to_string(),
        }
    })?;
    let owner_paths = changed
        .iter()
        .filter(|path| gate.matches(path))
        .cloned()
        .collect();
    let progress = StderrGateProgressSink;
    run_selections(
        store,
        main_root,
        checkout,
        vec![Selection {
            gate,
            triggered_by: None,
            owner_paths,
        }],
        session_id,
        cache_policy,
        GateRuntimeContext {
            fresh_checkout: false,
            slot_handoff: None,
            progress: &progress,
            admission_host: &crate::gate_admission::SystemAdmissionHost,
            deadline: None,
            comparison_base: None,
            storage,
        },
    )
}

struct GateOwnerLocks {
    locks: Vec<crate::file_lock::ExclusiveFileLock>,
}

impl Drop for GateOwnerLocks {
    /// Clear each holder line while the lock is still held, so the next run
    /// to take the lock never shows this run's checkout before it writes its
    /// own line: a reader then sees an empty line ("owner unknown"), not a
    /// stale one. A crash skips this, which is why readers also require the
    /// recorded holder process to still be running.
    fn drop(&mut self) {
        for lock in &self.locks {
            crate::warn_unrecorded("clear a gate owner lock holder line", lock.clear_holder());
        }
    }
}

impl GateOwnerLocks {
    /// Take every owner lock of `gate_name`, in a fixed order.
    ///
    /// A free lock is taken silently. A held one is named with its holder (the
    /// worker that wrote itself into the lock file) and re-reported every
    /// `report_every` until it frees, so a gate queued behind another never
    /// sits silent for minutes.
    #[cfg(test)]
    fn acquire(
        owner_dir: &Path,
        gate_name: &str,
        owner_paths: &[String],
        holder: &str,
        report_every: Duration,
        progress: &dyn GateProgressSink,
        waits: (&Path, Option<i64>),
    ) -> Result<Self, std::io::Error> {
        Self::acquire_bounded(
            owner_dir,
            gate_name,
            owner_paths,
            holder,
            report_every,
            progress,
            waits,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn acquire_bounded(
        owner_dir: &Path,
        gate_name: &str,
        owner_paths: &[String],
        holder: &str,
        report_every: Duration,
        progress: &dyn GateProgressSink,
        waits: (&Path, Option<i64>),
        deadline: Option<Instant>,
    ) -> Result<Self, std::io::Error> {
        std::fs::create_dir_all(owner_dir)?;
        let mut paths = gate_owner_lock_paths(owner_dir, gate_name, owner_paths);
        paths.sort();
        paths.dedup();

        // Every lock goes into the guard as soon as it is taken, so a later
        // lock that times out or fails still clears the holder lines of the
        // ones already taken before they are released.
        let mut acquired = Self {
            locks: Vec::with_capacity(paths.len()),
        };
        for path in paths {
            let started = Instant::now();
            let mut next_report = Duration::ZERO;
            // Recorded on the first contended poll, so `broker status` lists
            // this gate as waiting; removed when the lock is taken.
            let mut registration: Option<crate::waiters::WaitRegistration> = None;
            let lock = loop {
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "gate owner admission deadline exhausted",
                    ));
                }
                let file = crate::file_lock::open_lock_file(&path)?;
                if let Some(lock) = crate::file_lock::ExclusiveFileLock::try_acquire(file)? {
                    break lock;
                }
                if progress.early_verification_cancelled().is_some() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::WouldBlock,
                        "gate owner lock is occupied",
                    ));
                }
                let waited = started.elapsed();
                if waited >= next_report {
                    let held_by = describe_owner_lock_holder(&path);
                    progress.report(&format!(
                        "gate {gate_name} waiting for an owner lock held by {held_by} ({}s)",
                        waited.as_secs()
                    ));
                    let held_by = format!("held by {held_by}");
                    match registration.as_mut() {
                        Some(registration) => registration.update_holder(&held_by),
                        None => {
                            registration = Some(crate::waiters::WaitRegistration::start(
                                waits.0,
                                waits.1,
                                crate::waiters::WAIT_GATE_OWNER_LOCK,
                                &format!(
                                    "{gate_name} ({})",
                                    path.file_name()
                                        .map(|name| name.to_string_lossy())
                                        .unwrap_or_default()
                                ),
                                &held_by,
                            ));
                        }
                    }
                    next_report = waited + report_every;
                }
                let sleep = deadline
                    .map(|d| {
                        d.saturating_duration_since(Instant::now())
                            .min(OWNER_LOCK_POLL)
                    })
                    .unwrap_or(OWNER_LOCK_POLL);
                std::thread::sleep(sleep);
            };
            acquired.locks.push(lock);
            acquired
                .locks
                .last()
                .expect("the lock was just pushed")
                .record_holder(holder)?;
        }
        Ok(acquired)
    }

    /// Take every owner lock of `gate_name` only if none is held, without
    /// waiting or registering a waiter. `None` when one is held: the locks
    /// already taken are released (their holder lines cleared) on return.
    fn try_acquire(
        owner_dir: &Path,
        gate_name: &str,
        owner_paths: &[String],
        holder: &str,
    ) -> Result<Option<Self>, std::io::Error> {
        std::fs::create_dir_all(owner_dir)?;
        let mut paths = gate_owner_lock_paths(owner_dir, gate_name, owner_paths);
        paths.sort();
        paths.dedup();
        let mut acquired = Self {
            locks: Vec::with_capacity(paths.len()),
        };
        for path in paths {
            let file = crate::file_lock::open_lock_file(&path)?;
            let Some(lock) = crate::file_lock::ExclusiveFileLock::try_acquire(file)? else {
                return Ok(None);
            };
            acquired.locks.push(lock);
            acquired
                .locks
                .last()
                .expect("the lock was just pushed")
                .record_holder(holder)?;
        }
        Ok(Some(acquired))
    }

    /// Rewrite every holder line, still under the locks: after a handoff the
    /// gate runs in a different checkout than the one it waited for.
    fn record_holder(&self, holder: &str) -> Result<(), std::io::Error> {
        self.locks
            .iter()
            .try_for_each(|lock| lock.record_holder(holder))
    }
}

const OWNER_LOCK_POLL: Duration = Duration::from_millis(250);

/// Hold one owner lock of `main_root` with the holder line this binary
/// writes for `worker` running in `checkout`, until the returned guard drops.
#[cfg(test)]
pub(crate) fn hold_gate_owner_lock_for_tests(
    main_root: &Path,
    gate_name: &str,
    worker: &str,
    checkout: Option<&Path>,
) -> Box<dyn std::any::Any> {
    struct Quiet;
    impl GateProgressSink for Quiet {
        fn report(&self, _line: &str) {}
    }
    Box::new(
        GateOwnerLocks::acquire(
            &running_dir(main_root).join("owners"),
            gate_name,
            &[],
            &gate_owner_holder_record(worker, 1, checkout),
            Duration::from_secs(60),
            &Quiet,
            (main_root, None),
        )
        .expect("take a test owner lock"),
    )
}

/// Who an owner lock file says holds it: `session 812 for 3m10s`.
fn describe_owner_lock_holder(path: &Path) -> String {
    describe_owner_lock_holder_text(&std::fs::read_to_string(path).unwrap_or_default())
}

fn describe_owner_lock_holder_text(text: &str) -> String {
    let text = text.trim();
    if text.is_empty() {
        return "another gate run".into();
    }
    let mut fields = text.split_whitespace();
    let worker = fields.next().unwrap_or_default();
    let since_ms = fields
        .find_map(|field| field.strip_prefix("since="))
        .and_then(|value| value.parse::<i64>().ok());
    let who = match worker
        .strip_prefix('s')
        .and_then(|id| id.parse::<i64>().ok())
    {
        Some(session) => format!("session {session}"),
        None => match worker.strip_prefix('p') {
            Some(pid) => format!("process {pid}"),
            None => worker.to_string(),
        },
    };
    match since_ms {
        Some(since) => format!(
            "{who} for {}",
            crate::submit_progress::duration_label(crate::clock::epoch_ms() - since)
        ),
        None => who,
    }
}

fn gate_owner_lock_paths(
    owner_dir: &Path,
    gate_name: &str,
    owner_paths: &[String],
) -> Vec<PathBuf> {
    gate_owner_scope(owner_paths)
        .into_iter()
        .map(|scope| {
            let name = format!(
                "{}-{}-{:016x}.lock",
                lock_segment(gate_name),
                lock_segment(&scope),
                stable_hash(gate_name, &scope)
            );
            owner_dir.join(name)
        })
        .collect()
}

fn gate_owner_scope(owner_paths: &[String]) -> Vec<String> {
    if owner_paths.is_empty() {
        return vec!["all".into()];
    }
    let mut scope = owner_paths.to_vec();
    scope.sort();
    scope.dedup();
    scope
}

fn lock_segment(value: &str) -> String {
    let mut segment = String::new();
    let mut last_was_dash = false;
    for ch in value.chars() {
        let next = if ch.is_ascii_alphanumeric() {
            Some(ch.to_ascii_lowercase())
        } else if !last_was_dash {
            Some('-')
        } else {
            None
        };
        if let Some(ch) = next {
            segment.push(ch);
            last_was_dash = ch == '-';
        }
        if segment.len() >= 48 {
            break;
        }
    }
    let trimmed = segment.trim_matches('-');
    if trimmed.is_empty() {
        "scope".into()
    } else {
        trimmed.into()
    }
}

fn stable_hash(gate_name: &str, scope: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in gate_name
        .as_bytes()
        .iter()
        .copied()
        .chain([0])
        .chain(scope.as_bytes().iter().copied())
    {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn gate_worker_id(session_id: Option<i64>, gate_name: &str) -> String {
    let owner = match session_id {
        Some(session_id) => format!("s{session_id}"),
        None => format!("p{}", std::process::id()),
    };
    format!("{}-{}", owner, lock_segment(gate_name))
}

struct GateResourceRuntime {
    grant: crate::HostResourceGrant,
    ttl_seconds: u64,
    resource_db_path: PathBuf,
}

struct ManagedGateCacheRuntime {
    directory: PathBuf,
    provenance: ManagedGateCacheProvenance,
}

impl GateResourceRuntime {
    /// Unknown writer liveness retains named allocations. A shell exit or
    /// closed output pipe does not establish that its descendants are gone.
    fn finish(&mut self, writers_quiescent: bool) -> Option<String> {
        if writers_quiescent {
            return self
                .release()
                .err()
                .map(|error| format!("host resource release failed: {error}"));
        }
        let retained = crate::HostResourceCoordinator::open(&self.resource_db_path).and_then(
            |mut coordinator| {
                coordinator.quarantine(
                    &self.grant.lease.lease_id,
                    self.grant.lease.generation,
                    &self.grant.ownership_token,
                )
            },
        );
        let detail = match retained {
            Ok(lease) => {
                self.grant.lease = lease;
                "host resource lease quarantined".to_string()
            }
            Err(error) => format!("host resource lease retained; quarantine failed: {error}"),
        };
        Some(format!(
            "gate writer cleanup could not be confirmed; {detail}; inspect exact lease {} generation {} before reconciliation",
            self.grant.lease.lease_id, self.grant.lease.generation,
        ))
    }

    /// Extend the lease by its TTL. A gate holding its grant while it waits
    /// for a verification slot renews it here; a running gate renews it from
    /// its renewal thread.
    fn renew(&mut self) -> Result<(), crate::HostResourceError> {
        let mut coordinator = crate::HostResourceCoordinator::open(&self.resource_db_path)?;
        self.grant.lease = coordinator.renew(
            &self.grant.lease.lease_id,
            self.grant.lease.generation,
            &self.grant.ownership_token,
            self.ttl_seconds,
        )?;
        Ok(())
    }

    /// How often a held lease is renewed: a third of its TTL, and at least
    /// every heartbeat, as the running gate's renewal thread does.
    fn renewal_interval(&self) -> Duration {
        Duration::from_secs((self.ttl_seconds / 3).max(1)).min(heartbeat_interval())
    }

    fn release(&mut self) -> Result<(), crate::HostResourceError> {
        let mut coordinator = crate::HostResourceCoordinator::open(&self.resource_db_path)?;
        self.grant.lease = coordinator.release(
            &self.grant.lease.lease_id,
            self.grant.lease.generation,
            &self.grant.ownership_token,
        )?;
        // The gate wrote its managed cache: the storage worker re-measures
        // it first instead of waiting for its turn.
        if let Some(host_state) = self.resource_db_path.parent() {
            let prefix = managed_cache_lease_name("", "");
            // Placed on an adopted storage root (`[placement]`), the cache
            // is that root's `gates` entry, not the host cache's.
            let kind = {
                use crate::storage_ledger::placement;
                if placement::resolve(host_state, placement::Data::GateCaches)
                    .on_storage()
                    .is_some()
                {
                    crate::storage_ledger::RootKind::Storage
                } else {
                    crate::storage_ledger::RootKind::HostCache
                }
            };
            for allocation in &self.grant.lease.allocations {
                if let Some(rest) = allocation.value.strip_prefix(prefix.trim_end_matches(':'))
                    && let Some((repository, key)) = rest.trim_start_matches(':').split_once(':')
                {
                    crate::storage_ledger::note_written(
                        host_state,
                        kind,
                        &format!("gates/{repository}/{key}"),
                    );
                }
            }
        }
        Ok(())
    }
}

/// Give back a grant a gate holds while it has no slot (a handoff that failed,
/// was refused, or re-queues). A failed release is reported, and the lease
/// then lapses through its TTL and holder PID.
fn release_gate_resources(resource_runtime: &mut Option<GateResourceRuntime>) {
    if let Some(mut resources) = resource_runtime.take() {
        crate::warn_unrecorded(
            "release a gate's host resources it held for a verification slot",
            resources.release(),
        );
    }
}

/// Why a gate's host resources were not granted.
enum GateResourceRefusal {
    /// Ordinary contention: another holder or an earlier waiter has them.
    Contended(String),
    /// Anything waiting cannot resolve.
    Failed(String),
}

impl GateResourceRefusal {
    fn into_message(self) -> String {
        match self {
            Self::Contended(message) | Self::Failed(message) => message,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn acquire_gate_resources(
    gate: &Gate,
    repository: &str,
    checkout_root: &Path,
    tree: &str,
    worker_id: &str,
    progress: &dyn GateProgressSink,
    deadline: Option<Instant>,
    storage: GateStorageLocations,
) -> Result<Option<GateResourceRuntime>, String> {
    acquire_gate_resources_within(
        gate,
        repository,
        checkout_root,
        tree,
        worker_id,
        progress,
        deadline,
        storage,
        None,
    )
    .map_err(GateResourceRefusal::into_message)
}

/// [`acquire_gate_resources`], waiting at most `wait_limit` when one is given
/// (zero makes a single attempt that records no waiter), and telling ordinary
/// contention from other refusals.
///
/// `repository` is the coordination key the caller resolved while its
/// checkout existed: a gate waiting after it gave its verification slot back
/// no longer has that checkout, and resolving the key from a removed checkout
/// degrades to a different key, which would wait on (and lease) another cache.
#[allow(clippy::too_many_arguments)]
fn acquire_gate_resources_within(
    gate: &Gate,
    repository: &str,
    checkout_root: &Path,
    tree: &str,
    worker_id: &str,
    progress: &dyn GateProgressSink,
    deadline: Option<Instant>,
    storage: GateStorageLocations,
    wait_limit: Option<Duration>,
) -> Result<Option<GateResourceRuntime>, GateResourceRefusal> {
    if gate.resources.is_empty() && gate.managed_cache.is_none() {
        return Ok(None);
    }
    let worktree_fingerprint = sha256_text(&checkout_root.to_string_lossy());
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let request_id = sha256_text(&format!(
        "{repository}:{worktree_fingerprint}:{tree}:{}:{worker_id}:{nonce}",
        std::process::id()
    ));
    let mut resources = gate.resources.clone();
    if let Some(cache) = &gate.managed_cache {
        resources.push(crate::HostResourceRequirement {
            key: "managed_cache".into(),
            resource: crate::HostResourceKind::ExclusiveKey {
                name: managed_cache_lease_name(repository, &cache.key),
            },
        });
    }
    let request = crate::HostResourceRequest {
        schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
        request_id,
        repository: repository.to_owned(),
        worktree_fingerprint,
        run_id: format!("{}-{}", worker_id, short_tree_hash(tree)),
        ttl_seconds: gate.resource_ttl_seconds,
        holder_pid: Some(std::process::id()),
        resources,
    };
    let resource_db_path = storage
        .resource_db_path()
        .map_err(GateResourceRefusal::Failed)?;
    let mut coordinator = crate::HostResourceCoordinator::open(&resource_db_path)
        .map_err(|error| GateResourceRefusal::Failed(error.to_string()))?;
    let mut next_report = std::time::Instant::now();
    let configured_wait = Duration::from_secs(gate.resource_wait_seconds);
    let wait = if progress.early_verification_cancelled().is_some() {
        Duration::ZERO
    } else {
        deadline.map_or(configured_wait, |d| {
            d.saturating_duration_since(Instant::now())
                .min(configured_wait)
        })
    };
    let wait = wait_limit.map_or(wait, |limit| wait.min(limit));
    let grant = coordinator
        .acquire_with_wait(&request, wait, |message| {
            let now = std::time::Instant::now();
            if now >= next_report {
                progress.report(&format!(
                    "gate {} waiting for host resources: {}",
                    gate.name, message
                ));
                next_report = now + Duration::from_secs(5);
            }
        })
        .map_err(|error| match &error {
            crate::HostResourceError::Conflict { code, .. } if code == "resource_contention" => {
                GateResourceRefusal::Contended(error.to_string())
            }
            _ => GateResourceRefusal::Failed(error.to_string()),
        })?;
    Ok(Some(GateResourceRuntime {
        grant,
        ttl_seconds: gate.resource_ttl_seconds,
        resource_db_path,
    }))
}

/// Where a repository coordination key came from.
///
/// Both variants are stable across the worktrees of one repository. They
/// differ in what *else* they are stable across: an `origin` key names the
/// same repository from any clone on any machine, while the fallback names
/// one checkout on one machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RepositoryKeySource {
    Origin,
    MainCheckoutPath,
}

/// The coordination key for `repo`'s repository, and where it came from.
///
/// #170: resolved from the **main** checkout, never from the calling
/// worktree. Reading it from the caller gave every session its own
/// "repository", which silently turned a gate's `ExclusiveKey` pool into a
/// per-worktree no-op and made every worktree populate its own managed cache
/// from cold. Two configurations took that path:
///
/// - No `origin` at all, which #170 reports.
/// - A *relative* local-path `origin` such as `../upstream`, which
///   `parse_local_path` joins onto the resolving checkout's root. Linked
///   worktrees share the config but not the root, so they disagree for the
///   same reason. An absolute or network `origin` was always worktree-
///   independent and is unaffected.
pub(crate) fn repository_key(repo: &GitRepo) -> (String, RepositoryKeySource) {
    // Degrades to the calling checkout rather than failing: a key an
    // operator can still coordinate under beats a gate that cannot run. The
    // repository has to have become unreadable between discovery and here
    // for this to bind.
    let anchor = repo
        .main_root()
        .ok()
        .and_then(|root| GitRepo::discover(&root).ok());
    let anchor = anchor.as_ref().unwrap_or(repo);
    match anchor.resolve_remote_target("origin", None) {
        Ok(target) => (
            sha256_text(&target.coordination_key),
            RepositoryKeySource::Origin,
        ),
        // The main root's absolute path, not the bare directory name it used
        // to be: two unrelated origin-less repositories both called `app`
        // would otherwise share one key, one managed gate cache and one
        // exclusive pool -- and every non-UTF-8 name collided on the literal
        // `"repository"`. Host resources and managed caches are per-user
        // machine state, so a local path is exactly as durable as the things
        // it keys.
        Err(_) => (
            sha256_text(&anchor.root().to_string_lossy()),
            RepositoryKeySource::MainCheckoutPath,
        ),
    }
}

pub(crate) fn git_origin_fingerprint(repo: &GitRepo) -> String {
    repository_key(repo).0
}

fn prepare_managed_gate_cache(
    policy: Option<&ManagedGateCache>,
    repository: &str,
    checkout: &GitRepo,
    progress: &dyn GateProgressSink,
    gate_name: &str,
    storage: GateStorageLocations,
) -> Result<Option<ManagedGateCacheRuntime>, std::io::Error> {
    if policy.is_none() {
        return Ok(None);
    }
    let root = storage.gate_cache_dir().ok_or_else(|| {
        std::io::Error::other("cannot find per-user cache directory; set AETHYME_HOST_CACHE_DIR")
    })?;
    // Pruned units are staged beside the cache, under `root` (the host
    // cache, or the storage root `[placement]` names: the same volume as
    // the units), and handed to the storage worker, which removes every
    // root's `.aethyme-storage-evicting-*` leftovers in the background on
    // every pass; with the worker off, they go inline.
    let deferred_to = storage
        .resource_db_path()
        .ok()
        .and_then(|registry| registry.parent().map(Path::to_path_buf))
        .filter(|host_state| crate::storage_ledger::check::enabled(host_state));
    let mut runtime = prepare_managed_gate_cache_in(
        policy,
        repository,
        progress,
        gate_name,
        &root,
        deferred_to.as_deref(),
    )?;
    if let Some(runtime) = runtime.as_mut() {
        let files = checkout
            .working_state_files()
            .map_err(|error| std::io::Error::other(format!("list the tree's sources: {error}")))?;
        runtime.provenance.sources_refreshed =
            refresh_source_mtimes(checkout.root(), &files, SystemTime::now())?;
    }
    Ok(runtime)
}

/// Issue #391: the managed cache is one `CARGO_TARGET_DIR` shared by every
/// worktree of the repository. Cargo decides whether a workspace member is
/// fresh by comparing the mtimes of the sources its dep-info lists, resolved
/// against the *current* package root, with the artifact's own mtime; the
/// member's package id and metadata hash do not depend on which worktree it
/// lives in. So once worktree A has built into the cache, worktree B's
/// different but older sources look up to date and B's gate executes A's
/// code, then records that verdict against B's tree. Reproduced with two
/// worktrees of a two-crate workspace: the second build ran the first
/// tree's library in either order.
///
/// Advancing every file of the tree under test to `now` before the command
/// runs makes each of them newer than any artifact already in the cache, so
/// every workspace member (and every build script that watches a tree file)
/// is rebuilt from this tree. Registry and git dependencies are fingerprinted
/// by version and source id, not by mtime, so the expensive third-party
/// artifacts are still reused. Only mtimes change: file content, and with it
/// the tree hash the verdict is keyed on, stays identical.
///
/// Symlinks are skipped rather than followed, so the refresh never reaches
/// outside the checkout; a symlinked source is still read through its
/// target, which the tree does not own. A tracked path deleted in the
/// worktree is skipped. Any other failure is an error: a gate that cannot
/// prove it will rebuild from its own tree must not run.
fn refresh_source_mtimes(
    root: &Path,
    files: &[String],
    now: SystemTime,
) -> Result<u64, std::io::Error> {
    let mut refreshed = 0_u64;
    for relative in files {
        let path = root.join(relative);
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(with_path(error, "inspect", &path)),
        };
        if !metadata.file_type().is_file() {
            continue;
        }
        // futimens needs ownership, not write access, so a read-only
        // handle also refreshes read-only files.
        std::fs::File::open(&path)
            .and_then(|file| file.set_modified(now))
            .map_err(|error| with_path(error, "refresh the mtime of", &path))?;
        refreshed += 1;
    }
    Ok(refreshed)
}

fn with_path(error: std::io::Error, action: &str, path: &Path) -> std::io::Error {
    std::io::Error::new(
        error.kind(),
        format!("{action} {}: {error}", path.display()),
    )
}

/// The pruned-units record inside a managed cache: which units prunes
/// staged (the gate's own, or the storage worker's between gates), read
/// after the next gate's build to count the units it rebuilt.
pub(crate) const PRUNED_UNITS_MARKER: &str = ".aethyme-pruned-units";

/// After a gate's build: count the units the pruned-units record names that
/// cargo rebuilt with the very hash a prune removed (the prune misjudged
/// them as unused), then remove the record. Read after the build, not
/// before it: a prune the storage worker made between gates has had no
/// build yet when the next gate starts, so counting then always found
/// nothing. Returns how many were rebuilt (`None`: no record).
pub(crate) fn count_units_rebuilt_after_prune(directory: &Path) -> Option<u64> {
    let marker = directory.join(PRUNED_UNITS_MARKER);
    let text = std::fs::read_to_string(&marker).ok()?;
    let staged: Vec<String> = text
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    let rebuilt = crate::cargo_target_prune::rebuilt_units(directory, &staged);
    crate::phase_telemetry::attach(
        "managed_cache_prune",
        serde_json::json!({"rebuilt_after_previous_prune": rebuilt}),
    );
    for _ in 0..rebuilt {
        crate::phase_telemetry::add(
            "managed_cache_prune_rebuilt_unit",
            std::time::Duration::ZERO,
        );
    }
    crate::warn_unrecorded(
        "remove the pruned-units record",
        std::fs::remove_file(&marker),
    );
    Some(rebuilt)
}

/// Add `staged` to the pruned-units record of the cache at `directory`
/// (one unit per line), keeping what an earlier prune recorded and no build
/// has counted yet.
pub(crate) fn append_pruned_units(directory: &Path, staged: &[String]) {
    let marker = directory.join(PRUNED_UNITS_MARKER);
    let mut lines: Vec<String> = std::fs::read_to_string(&marker)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    lines.extend(staged.iter().cloned());
    crate::warn_unrecorded(
        "record the pruned units",
        std::fs::write(&marker, lines.join("\n")),
    );
}

/// How long a gate may spend moving superseded units out of its managed
/// cache before it runs its command.
const MANAGED_CACHE_PRUNE_BUDGET: Duration = Duration::from_secs(5);

fn prepare_managed_gate_cache_in(
    policy: Option<&ManagedGateCache>,
    repository: &str,
    progress: &dyn GateProgressSink,
    gate_name: &str,
    root: &Path,
    deferred_to: Option<&Path>,
) -> Result<Option<ManagedGateCacheRuntime>, std::io::Error> {
    let deferred_deletion = deferred_to.is_some();
    let Some(policy) = policy else {
        return Ok(None);
    };
    std::fs::create_dir_all(root)?;
    // The host cache is private; an adopted storage root is the owner's
    // directory (it holds other data), so only its `gates` is made private.
    if root
        .join(crate::storage_ledger::STORAGE_ROOT_MARKER)
        .is_file()
    {
        let gates = root.join("gates");
        std::fs::create_dir_all(&gates)?;
        crate::host_state::protect_host_state_path(&gates, true)?;
    } else {
        crate::host_state::protect_host_state_path(root, true)?;
    }
    let repository_root = root.join("gates").join(repository);
    std::fs::create_dir_all(&repository_root)?;
    let directory = repository_root.join(&policy.key);
    let usage_before = match directory_usage(&directory) {
        Ok(usage) => usage,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            crate::disk_headroom::DirectoryUsage::default()
        }
        Err(error) => return Err(error),
    };
    let bytes_before = usage_before.bytes;
    // Rebuilt units are counted after the build
    // (`count_units_rebuilt_after_prune`), whoever pruned.
    // Over its ceiling, first move superseded build units (earlier
    // generations of a unit nothing has read since its successor was built)
    // out of the tree, down to three quarters of the ceiling, so the next
    // build keeps what it uses. The in-band part only renames, within
    // MANAGED_CACHE_PRUNE_BUDGET; deletion is deferred. Rotate the whole tree
    // only when that did not bring it under the ceiling. This gate already
    // holds the cache's exclusive lease.
    let mut bytes_after_prune = bytes_before;
    if bytes_before > policy.max_bytes {
        let _span = crate::phase_telemetry::span("managed_cache_prune");
        let low_water = policy.max_bytes / 4 * 3;
        let staging = root.join(format!(
            ".aethyme-storage-evicting-{}-{}-pruned",
            std::process::id(),
            epoch_ms()
        ));
        let pruned = crate::cargo_target_prune::prune_superseded_units(
            &directory,
            &staging,
            bytes_before.saturating_sub(low_water),
            Instant::now() + MANAGED_CACHE_PRUNE_BUDGET,
        );
        bytes_after_prune = bytes_before.saturating_sub(pruned.bytes);
        crate::phase_telemetry::attach(
            "managed_cache_prune",
            serde_json::json!({
                "candidates": pruned.candidates,
                "units": pruned.units,
                "bytes": pruned.bytes,
                "deadline_stopped": pruned.deadline_stopped,
                "deletion_deferred": deferred_deletion,
            }),
        );
        for _ in 0..pruned.units {
            crate::phase_telemetry::add(
                "managed_cache_prune_staged_unit",
                std::time::Duration::ZERO,
            );
        }
        if pruned.deadline_stopped {
            crate::phase_telemetry::add(
                "managed_cache_prune_deadline_stop",
                std::time::Duration::ZERO,
            );
        }
        if pruned.units > 0 {
            progress.report(&format!(
                "gate {gate_name} pruned {} superseded build units ({} bytes) from managed cache {}",
                pruned.units, pruned.bytes, policy.key
            ));
            append_pruned_units(&directory, &pruned.staged);
        }
        if staging.exists()
            && let Some(host_state) = deferred_to
        {
            // The worker reads the size from here for `broker status`, and
            // is started now so the space comes back within its pass.
            crate::warn_unrecorded(
                "record the staged prune's size",
                std::fs::write(
                    root.join(format!(
                        "{}{}",
                        staging
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                        crate::storage_ledger::check::STAGED_BYTES_SUFFIX
                    )),
                    pruned.bytes.to_string(),
                ),
            );
            crate::storage_ledger::check::request_staged_deletion(host_state);
        }
        if staging.exists() && !deferred_deletion {
            let _span = crate::phase_telemetry::span("managed_cache_prune_inline_delete");
            crate::warn_unrecorded(
                "delete the pruned units",
                crate::storage_ledger::evict::delete_tree(&staging, &mut || {}, None).map(drop),
            );
        }
    }
    let rotated_before_run = bytes_after_prune > policy.max_bytes;
    if rotated_before_run {
        progress.report(&format!(
            "gate {gate_name} rotating managed cache {} ({} bytes exceeds {} bytes)",
            policy.key, bytes_after_prune, policy.max_bytes
        ));
        let retired = repository_root.join(format!(
            ".{}.retired-{}-{}",
            policy.key,
            epoch_ms(),
            std::process::id()
        ));
        std::fs::rename(&directory, &retired)?;
        std::fs::create_dir_all(&directory)?;
        std::fs::remove_dir_all(retired)?;
    } else {
        std::fs::create_dir_all(&directory)?;
    }
    Ok(Some(ManagedGateCacheRuntime {
        directory,
        provenance: ManagedGateCacheProvenance {
            key: policy.key.clone(),
            max_bytes: policy.max_bytes,
            bytes_before,
            bytes_after: None,
            inodes_before: usage_before.inodes,
            inodes_after: None,
            rotated_before_run,
            sources_refreshed: 0,
        },
    }))
}

fn directory_usage(path: &Path) -> Result<crate::disk_headroom::DirectoryUsage, std::io::Error> {
    crate::disk_headroom::directory_usage_without_following_links(path)
}

fn sha256_text(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GateStorageProbe {
    label: &'static str,
    path: PathBuf,
}

fn gate_storage_probes(
    main_root: &Path,
    database_path: &Path,
    checkout: &GitRepo,
    gate: &Gate,
    storage: GateStorageLocations,
) -> Vec<GateStorageProbe> {
    let mut probes = vec![
        GateStorageProbe {
            label: "repository state and gate output",
            path: main_root.join(".aethyme"),
        },
        GateStorageProbe {
            label: "broker database",
            path: database_path.parent().unwrap_or(main_root).to_path_buf(),
        },
        GateStorageProbe {
            label: "gate checkout",
            path: checkout.root().to_path_buf(),
        },
    ];
    if let (Some(cache_key), Some(cache_root)) =
        (gate.managed_cache.as_ref(), storage.gate_cache_dir())
    {
        let repository = git_origin_fingerprint(checkout);
        probes.push(GateStorageProbe {
            label: "managed gate cache",
            path: cache_root
                .join("gates")
                .join(repository)
                .join(&cache_key.key),
        });
    }
    if (!gate.resources.is_empty() || gate.managed_cache.is_some())
        && let Ok(database) = storage.resource_db_path()
    {
        probes.push(GateStorageProbe {
            label: "host resource database",
            path: database.parent().unwrap_or(main_root).to_path_buf(),
        });
    }
    probes
}

fn gate_storage_refusal(main_root: &Path, probes: &[GateStorageProbe]) -> Option<String> {
    gate_storage_refusal_with(
        probes,
        crate::verification::removable_volume_unavailable_reason,
        |path| {
            use std::os::unix::fs::MetadataExt;
            path.ancestors()
                .find_map(|ancestor| std::fs::metadata(ancestor).ok())
                .map(|metadata| metadata.dev())
        },
        |path| crate::disk_headroom::available_headroom_at_or_above_for(main_root, path),
    )
}

fn gate_storage_refusal_with(
    probes: &[GateStorageProbe],
    mut unavailable: impl FnMut(&Path) -> Option<String>,
    mut device_for: impl FnMut(&Path) -> Option<u64>,
    mut headroom_for: impl FnMut(&Path) -> Option<crate::disk_headroom::DiskHeadroom>,
) -> Option<String> {
    let mut known_devices = std::collections::HashSet::new();
    for probe in probes {
        if let Some(reason) = unavailable(&probe.path) {
            return Some(format!(
                "{} storage at {} is unavailable: {reason}",
                probe.label,
                probe.path.display()
            ));
        }

        let device = device_for(&probe.path);
        if device.is_some_and(|device| !known_devices.insert(device)) {
            continue;
        }
        let headroom = headroom_for(&probe.path);
        if let Some(reason) = crate::disk_headroom::refusal_with_headroom(
            headroom.map(|reading| reading.bytes),
            headroom.and_then(|reading| reading.inodes),
            crate::DEFAULT_GATE_HEADROOM_BYTES,
            crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
        ) {
            return Some(format!(
                "{} storage at {} is below the gate reserve: {reason}",
                probe.label,
                probe.path.display()
            ));
        }
    }
    None
}

fn gate_storage_admission_refusal(
    store: &BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    gate: &Gate,
    storage: GateStorageLocations,
) -> Option<String> {
    if gate.managed_cache.is_some() && storage.gate_cache_dir().is_none() {
        return Some(
            "the broker's captured host cache directory is unavailable for this managed cache"
                .into(),
        );
    }
    if (!gate.resources.is_empty() || gate.managed_cache.is_some())
        && let Err(error) = storage.resource_db_path()
    {
        return Some(format!(
            "host resource database storage is unavailable: {error}"
        ));
    }
    let probes = gate_storage_probes(main_root, store.db_path(), checkout, gate, storage);
    gate_storage_refusal(main_root, &probes)
}

fn broker_database_storage_refusal(store: &BrokerStore, main_root: &Path) -> Option<String> {
    let path = store.db_path().parent().unwrap_or(main_root).to_path_buf();
    if let Some(reason) = crate::verification::removable_volume_unavailable_reason(&path) {
        return Some(format!(
            "broker database storage at {} is unavailable: {reason}",
            path.display()
        ));
    }
    let Some(headroom) = crate::disk_headroom::available_headroom_at_or_above_for(main_root, &path)
    else {
        return Some(format!(
            "broker database storage headroom could not be measured at {}",
            path.display()
        ));
    };
    crate::disk_headroom::refusal_with_headroom(
        Some(headroom.bytes),
        headroom.inodes,
        crate::DEFAULT_GATE_HEADROOM_BYTES,
        crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
    )
    .map(|reason| {
        format!(
            "broker database storage at {} is below the gate reserve: {reason}",
            path.display()
        )
    })
}

/// Shared executor for a pre-computed selection: cheap-first order (the
/// selection preserves `load_gates` sorting), tree-hash caching, one
/// process group per gate, fail-fast.
fn run_selections(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    selections: Vec<Selection<'_>>,
    session_id: Option<i64>,
    cache_policy: CachePolicy,
    runtime: GateRuntimeContext<'_>,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    // This must precede cache lookup as well as execution: cached success
    // cannot certify a checkout with potentially missing gate inputs.
    checkout.require_complete_gate_checkout()?;
    let storage = runtime.storage.clone();
    run_selections_with_admission(
        store,
        main_root,
        checkout,
        selections,
        session_id,
        cache_policy,
        runtime,
        broker_database_storage_refusal,
        move |store, main_root, checkout, gate| {
            gate_storage_admission_refusal(store, main_root, checkout, gate, storage.clone())
        },
    )
}

/// Own the per-gate marker from preflight through command settlement. A known
/// not-started path removes it explicitly; Drop is the conservative fallback
/// for early errors and leaves any running/ambiguous marker untouched.
struct GateArtifactUseGuard {
    producer: Option<crate::file_lock::artifact_use::ArtifactUseProducer>,
    no_spawn_proven: bool,
}

impl GateArtifactUseGuard {
    #[cfg(test)]
    fn without_marker() -> Self {
        Self {
            producer: None,
            no_spawn_proven: true,
        }
    }

    #[cfg(test)]
    fn with_producer(producer: crate::file_lock::artifact_use::ArtifactUseProducer) -> Self {
        Self {
            producer: Some(producer),
            no_spawn_proven: true,
        }
    }

    fn producer_mut(&mut self) -> Option<&mut crate::file_lock::artifact_use::ArtifactUseProducer> {
        self.producer.as_mut()
    }

    fn finish_not_started(&mut self) -> std::io::Result<()> {
        let Some(producer) = self.producer.as_mut() else {
            return Ok(());
        };
        if !producer.is_pre_dispatch() {
            return Ok(());
        }
        if !self.no_spawn_proven {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "gate producer may have dispatched a checkout writer; retain its marker",
            ));
        }
        producer.finish_not_started()
    }

    fn dispatch_attempted(&mut self) {
        self.no_spawn_proven = false;
    }

    fn confirm_no_spawn_or_quiescence(&mut self) {
        self.no_spawn_proven = true;
    }
}

impl Drop for GateArtifactUseGuard {
    fn drop(&mut self) {
        if let Err(error) = self.finish_not_started() {
            crate::warn_unrecorded(
                "settle a gate pre-dispatch artifact marker",
                Err::<(), _>(error),
            );
        }
    }
}

/// Publish the existing durable producer marker while holding the same short
/// lifecycle claim used by checkout removal. The claim orders the status/path
/// check and marker creation; it is released before gate admission can wait.
fn begin_gate_artifact_use(
    store: &BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    session_id: Option<i64>,
    deadline: Option<Instant>,
) -> Result<GateArtifactUseGuard, crate::broker::BrokerOpError> {
    let _span = crate::phase_telemetry::span("gate_artifact_marker");
    // Unsupported targets keep their established gate behavior. The matching
    // reclaimer returns ProtocolUnavailable there, so no automatic deletion
    // authority is enabled on a target without this producer protocol.
    if !cfg!(unix) {
        return Ok(GateArtifactUseGuard {
            producer: None,
            no_spawn_proven: true,
        });
    }

    store.require_live_schema_compatible()?;
    let canonical_main = main_root
        .canonicalize()
        .map_err(|source| crate::BrokerError::Io {
            path: main_root.to_path_buf(),
            source,
        })?;
    let primary_repo = GitRepo::discover(&canonical_main)?;
    let primary_repo_root =
        primary_repo
            .root()
            .canonicalize()
            .map_err(|source| crate::BrokerError::Io {
                path: primary_repo.root().to_path_buf(),
                source,
            })?;
    let common_dir = primary_repo
        .git_common_dir()?
        .canonicalize()
        .map_err(|source| crate::BrokerError::Io {
            path: canonical_main.join(".git"),
            source,
        })?;
    if primary_repo_root != canonical_main || common_dir.parent() != Some(canonical_main.as_path())
    {
        return Err(crate::git::GitError::UntrustedOutput {
            detail: "gate admission could not confirm the primary repository identity".into(),
        }
        .into());
    }

    // Gate producers share this short claim with checkout retirement. Wait for
    // transient producers, but never past the caller's bounded gate window.
    let wait = deadline
        .map(|deadline| deadline.saturating_duration_since(Instant::now()))
        .unwrap_or(Duration::from_secs(10))
        .min(Duration::from_secs(10));
    if wait.is_zero() {
        return Err(crate::BrokerError::Io {
            path: canonical_main.join(".aethyme/run/worktree-lifecycle.lock"),
            source: std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "gate admission deadline exhausted",
            ),
        }
        .into());
    }
    let lifecycle_claim =
        crate::file_lock::acquire_repository_lifecycle_lock_with_wait(&canonical_main, wait)
            .map_err(|source| crate::BrokerError::Io {
                path: canonical_main.join(".aethyme/run/worktree-lifecycle.lock"),
                source,
            })?;
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Err(crate::BrokerError::Io {
            path: canonical_main.join(".aethyme/run/worktree-lifecycle.lock"),
            source: std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "gate admission deadline exhausted",
            ),
        }
        .into());
    }
    store.require_live_schema_compatible()?;

    let checkout_root =
        checkout
            .root()
            .canonicalize()
            .map_err(|source| crate::BrokerError::Io {
                path: checkout.root().to_path_buf(),
                source,
            })?;
    let marker_session_id = if let Some(session_id) = session_id {
        let session = store.session(session_id)?;
        if session.status.is_closed() || session.cleanup_state != crate::SessionCleanupState::Open {
            return Err(crate::broker::BrokerOpError::ClosedSessionOperation {
                session_id,
                repository_root: canonical_main.to_string_lossy().into_owned(),
            });
        }
        let session_root = Path::new(&session.worktree_path)
            .canonicalize()
            .map_err(|source| crate::BrokerError::Io {
                path: PathBuf::from(&session.worktree_path),
                source,
            })?;
        if session_root != checkout_root {
            // Submission gates run in a temporary linked worktree. Permit that
            // lane only when it shares the still-open session's Git common dir.
            let session_repo = GitRepo::discover(&session_root)?;
            let session_common =
                session_repo
                    .git_common_dir()?
                    .canonicalize()
                    .map_err(|source| crate::BrokerError::Io {
                        path: session_root.join(".git"),
                        source,
                    })?;
            let checkout_common = checkout
                .git_common_dir()?
                .canonicalize()
                .map_err(|source| crate::BrokerError::Io {
                    path: checkout_root.join(".git"),
                    source,
                })?;
            if session_common != checkout_common {
                return Err(crate::git::GitError::UntrustedOutput {
                    detail: format!(
                        "gate checkout {} does not match session {session_id}'s worktree or Git common directory",
                        checkout_root.display()
                    ),
                }
                .into());
            }
        }
        session_id
    } else {
        let checkout_text = checkout_root.to_string_lossy().into_owned();
        match store.session_for_worktree(&checkout_text)? {
            Some(session)
                if session.status.is_closed()
                    || session.cleanup_state != crate::SessionCleanupState::Open =>
            {
                return Err(crate::broker::BrokerOpError::ClosedSessionOperation {
                    session_id: session.id,
                    repository_root: canonical_main.to_string_lossy().into_owned(),
                });
            }
            Some(session) => session.id,
            None => {
                if let Some(session) = store.closed_session_for_worktree(&checkout_text)? {
                    return Err(crate::broker::BrokerOpError::ClosedSessionOperation {
                        session_id: session.id,
                        repository_root: canonical_main.to_string_lossy().into_owned(),
                    });
                }
                0
            }
        }
    };

    let admission = crate::file_lock::artifact_use::begin_artifact_use_nonblocking(
        &canonical_main,
        &checkout_root,
        marker_session_id,
        &crate::file_lock::artifact_use::invocation_id("gate", marker_session_id),
    )
    .map_err(|source| crate::BrokerError::Io {
        path: checkout_root.clone(),
        source,
    })?;
    drop(lifecycle_claim);
    let producer = match admission {
        crate::file_lock::artifact_use::ArtifactUseAdmission::Admitted(producer) => Some(*producer),
        crate::file_lock::artifact_use::ArtifactUseAdmission::ProtocolUnavailable => None,
    };
    Ok(GateArtifactUseGuard {
        producer,
        no_spawn_proven: true,
    })
}

/// Hash the existing cache identity into a bounded set of persistent locks.
fn gate_verdict_shard(gate: &Gate, tree: &str, profile: &str) -> u16 {
    let mut digest = Sha256::new();
    for key in [&gate.name, tree, &gate.definition_hash, profile] {
        digest.update(key.len().to_le_bytes());
        digest.update(key.as_bytes());
    }
    let digest = digest.finalize();
    u16::from_be_bytes([digest[0], digest[1]]) & 0x0fff
}

fn claim_gate_verdict(
    main_root: &Path,
    shard: u16,
    deadline: Option<Instant>,
    progress: &dyn GateProgressSink,
) -> std::io::Result<(Option<crate::file_lock::ExclusiveFileLock>, bool)> {
    let lock = crate::file_lock::ExclusiveFileLock::try_acquire(
        crate::file_lock::open_gate_verdict_lock(main_root, shard)?,
    )?;
    if lock.is_some() || progress.early_verification_cancelled().is_some() {
        return Ok((lock, false));
    }

    let _span = crate::phase_telemetry::span("gate_verdict_wait");
    let limit = Instant::now() + Duration::from_secs(60);
    let deadline = deadline.map_or(limit, |deadline| deadline.min(limit));
    progress.report("Waiting for an in-flight gate verdict");
    while Instant::now() < deadline {
        std::thread::sleep(
            Duration::from_millis(50).min(deadline.saturating_duration_since(Instant::now())),
        );
        if let Some(lock) = crate::file_lock::ExclusiveFileLock::try_acquire(
            crate::file_lock::open_gate_verdict_lock(main_root, shard)?,
        )? {
            return Ok((Some(lock), true));
        }
    }

    Ok((None, true))
}

/// Keeps both storage admission probes injectable for ordering regressions.
#[allow(clippy::too_many_arguments)]
fn run_selections_with_admission<CachedEventAdmission, GateAdmission>(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    selections: Vec<Selection<'_>>,
    session_id: Option<i64>,
    cache_policy: CachePolicy,
    runtime: GateRuntimeContext<'_>,
    database_write_admission: CachedEventAdmission,
    gate_admission: GateAdmission,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError>
where
    CachedEventAdmission: FnMut(&BrokerStore, &Path) -> Option<String>,
    GateAdmission: FnMut(&BrokerStore, &Path, &GitRepo, &Gate) -> Option<String>,
{
    run_selections_with_profile_capture(
        store,
        main_root,
        checkout,
        selections,
        session_id,
        cache_policy,
        runtime,
        database_write_admission,
        gate_admission,
        crate::gate_profile::ExecutionProfile::capture,
    )
}

/// The telemetry/cache ordering tests supply a fixed profile, rather than
/// depending on unrelated host tool probes completing before their deadline.
/// Production callers always pass the real bounded capture above.
#[allow(clippy::too_many_arguments)]
fn run_selections_with_profile_capture<CachedEventAdmission, GateAdmission, CaptureProfile>(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    selections: Vec<Selection<'_>>,
    session_id: Option<i64>,
    cache_policy: CachePolicy,
    runtime: GateRuntimeContext<'_>,
    mut database_write_admission: CachedEventAdmission,
    mut gate_admission: GateAdmission,
    mut capture_profile: CaptureProfile,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError>
where
    CachedEventAdmission: FnMut(&BrokerStore, &Path) -> Option<String>,
    GateAdmission: FnMut(&BrokerStore, &Path, &GitRepo, &Gate) -> Option<String>,
    CaptureProfile: FnMut(&Path, Option<&std::ffi::OsStr>) -> crate::gate_profile::ExecutionProfile,
{
    let progress = runtime.progress;
    let early_verification = progress.early_verification_cancelled().is_some();
    let admission_host = runtime.admission_host;
    let mut invocation_artifact_use = Some(begin_gate_artifact_use(
        store,
        main_root,
        checkout,
        session_id,
        runtime.deadline,
    )?);
    invocation_artifact_use
        .as_mut()
        .expect("invocation marker was just created")
        .dispatch_attempted();
    let hash = {
        let _span = crate::phase_telemetry::span("gate_inputs_tree_hash");
        if runtime.fresh_checkout {
            checkout.working_tree_hash_observation_for_fresh_checkout()
        } else {
            checkout.working_tree_hash_observation()
        }
    };
    if hash.writers_quiescent {
        invocation_artifact_use
            .as_mut()
            .expect("invocation marker remains until a gate is selected")
            .confirm_no_spawn_or_quiescence();
    }
    // A timeout or output-cap failure may have stopped every owned writer.
    // Settle that proven case too; unresolved cleanup keeps its marker.
    let tree = hash.result?;
    if let Some(session_id) = session_id
        && !early_verification
    {
        // This stop/recovery pass precedes admission for a new gate so
        // obsolete process groups are stopped promptly. It records one
        // cancellation row per stale pidfile; these writes reconcile existing
        // runs, not a new dispatch. If a row write fails, the error leaves that
        // pidfile for a later recovery pass.
        let _span = crate::phase_telemetry::span("gate_cancel_obsolete_runs");
        cancel_obsolete_runs(store, main_root, session_id, &tree)?;
    }

    let log_dir = main_root.join(".aethyme/logs/gates");
    let run_dir = running_dir(main_root);
    // Written into each owner lock so automatic checkout removal can tell
    // this run's checkout from others; unresolvable means "owner unknown".
    let mut gate_checkout_root = std::fs::canonicalize(checkout.root()).ok();
    // A slot handoff replaces the checkout: the same commit, materialized in
    // whichever slot was re-acquired. `checkout_released` is set while no
    // slot is held, so nothing reads a checkout that is no longer this run's.
    let slot_handoff = runtime.slot_handoff.filter(|_| !early_verification);
    let original_checkout = checkout;
    let mut handed_off_checkout: Option<GitRepo> = None;
    let mut checkout_released = false;

    let mut outcomes = Vec::new();
    let mut expensive_advisories_surfaced = false;
    let mut subprocess_path = None;
    let mut subprocess_path_captured = false;
    let mut execution_profile = None;
    'gates: for selection in selections {
        let checkout = handed_off_checkout.as_ref().unwrap_or(original_checkout);
        if progress.early_verification_cancelled() == Some(true)
            || (early_verification
                && runtime
                    .deadline
                    .is_some_and(|deadline| Instant::now() >= deadline))
        {
            break;
        }
        if !subprocess_path_captured {
            subprocess_path = crate::git::sanitized_subprocess_path();
            subprocess_path_captured = true;
        }
        let bounded_gate;
        let gate = if let Some(deadline) = runtime.deadline {
            bounded_gate = {
                let mut gate = selection.gate.clone();
                gate.resource_wait_seconds = gate
                    .resource_wait_seconds
                    .min(deadline.saturating_duration_since(Instant::now()).as_secs());
                gate
            };
            &bounded_gate
        } else {
            selection.gate
        };
        let worker_id = gate_worker_id(session_id, &gate.name);
        let mut artifact_use = invocation_artifact_use.take();
        if gate.cache && execution_profile.is_none() {
            let mut profile_guard = match artifact_use.take() {
                Some(profile_guard) => profile_guard,
                None => begin_gate_artifact_use(
                    store,
                    main_root,
                    checkout,
                    session_id,
                    runtime.deadline,
                )?,
            };
            // Profile capture runs repository-selected binaries before the
            // cache lookup. Retain the durable pre-dispatch marker unless the
            // capture reports that every owned probe group was reaped or did
            // not spawn.
            profile_guard.dispatch_attempted();
            // The comparison base is deliberately not part of this identity:
            // a gate that reads `AETHYME_GATE_BASE_COMMIT` must set
            // `cache = false`, so a cached verdict depends only on the tree,
            // gate definition and execution profile, and a session's proof
            // stays reusable by a submission of the same tree.
            let profile = {
                let _span = crate::phase_telemetry::span("gate_execution_profile");
                capture_profile(checkout.root(), subprocess_path.as_deref())
            };
            if !profile.writers_quiescent() {
                return Err(crate::BrokerError::Io {
                    path: checkout.root().to_path_buf(),
                    source: std::io::Error::other(format!(
                        "execution-profile probe quiescence is unknown ({}); gate dispatch refused and artifact-use marker retained",
                        profile.incomplete()
                    )),
                }
                .into());
            }
            profile_guard.confirm_no_spawn_or_quiescence();
            artifact_use = Some(profile_guard);
            execution_profile = Some(profile);
        }
        let profile = if gate.cache {
            execution_profile.as_ref()
        } else {
            None
        };
        let cache_provenance = profile.map(crate::gate_profile::ExecutionProfile::provenance);
        // Cache: conclusive result for this exact tree, any session. The
        // hit is recorded as an event so saved execution time is
        // measurable (kill-criterion accounting). Gates that inspect
        // commit metadata must opt out: the tree can stay identical while
        // commit bodies change.
        let wait_started = Instant::now();
        let eligible = cache_policy == CachePolicy::Use && gate.cache;
        let profile_digest = eligible
            .then(|| profile.and_then(crate::gate_profile::ExecutionProfile::digest))
            .flatten();
        if early_verification && profile_digest.is_none() {
            progress.report(
                "Early verification skipped because this gate has no reusable execution profile",
            );
            break;
        }
        let lookup = |store: &BrokerStore, digest| {
            store.cached_gate_result_for_execution_profile(
                &gate.name,
                &tree,
                &gate.definition_hash,
                digest,
            )
        };
        let mut cached_result = profile_digest
            .map(|digest| lookup(store, digest))
            .transpose()?
            .flatten();
        let mut shared_wait = false;
        // Hold the producer claim until the command's result is durable.
        let mut verdict_claim = None;
        if cached_result.is_none() {
            if artifact_use.is_none() {
                artifact_use = Some(begin_gate_artifact_use(
                    store,
                    main_root,
                    checkout,
                    session_id,
                    runtime.deadline,
                )?);
            }
            // A completed cache hit remains available during storage pressure.
            // A miss must pass admission before creating its rendezvous file.
            if let Some(diagnostic) = gate_admission(store, main_root, checkout, gate) {
                artifact_use
                    .as_mut()
                    .expect("storage admission has an artifact marker")
                    .finish_not_started()
                    .map_err(|source| crate::BrokerError::Io {
                        path: checkout.root().to_path_buf(),
                        source,
                    })?;
                let database_refusal = database_write_admission(store, main_root);
                outcomes.push(gate_storage_resource_failure(
                    store,
                    gate,
                    &tree,
                    session_id,
                    &diagnostic,
                    database_refusal.as_deref(),
                    progress,
                )?);
                break;
            }

            if let Some(digest) = profile_digest {
                let shard = gate_verdict_shard(gate, &tree, digest);
                (verdict_claim, shared_wait) =
                    claim_gate_verdict(main_root, shard, runtime.deadline, progress).map_err(
                        |source| crate::BrokerError::Io {
                            path: main_root.join(".aethyme/run"),
                            source,
                        },
                    )?;
                if early_verification && verdict_claim.is_none() {
                    break;
                }
                if shared_wait {
                    let marker = artifact_use
                        .as_mut()
                        .expect("verdict wait has an artifact marker");
                    marker.dispatch_attempted();
                    let observation = {
                        let _span = crate::phase_telemetry::span("gate_shared_wait_tree_hash");
                        checkout.working_tree_hash_observation()
                    };
                    if observation.writers_quiescent {
                        marker.confirm_no_spawn_or_quiescence();
                    }
                    if observation.result? != tree {
                        return Err(crate::BrokerError::Io {
                            path: checkout.root().to_path_buf(),
                            source: std::io::Error::other(
                                "gate inputs changed while waiting for a shared verdict; retry against the current tree",
                            ),
                        }.into());
                    }
                }
                cached_result = lookup(store, digest)?;
                if cached_result.is_none() && verdict_claim.is_none() {
                    outcomes.push(gate_storage_resource_failure(
                        store,
                        gate,
                        &tree,
                        session_id,
                        "shared gate verdict wait expired; retry after the in-flight run completes",
                        database_write_admission(store, main_root).as_deref(),
                        progress,
                    )?);
                    break;
                }
            }
        }
        if eligible && profile_digest.is_none() {
            progress.report(&format!(
                "gate {} cache unavailable: execution profile could not be captured ({})",
                gate.name,
                profile.map_or_else(String::new, |profile| profile.incomplete())
            ));
        }
        if let Some(hit) = cached_result {
            let shared_wait_ms = shared_wait.then(|| wait_started.elapsed().as_millis() as i64);
            drop(verdict_claim);
            if shared_wait {
                let _span = crate::phase_telemetry::span("gate_verdict_joined");
            }
            if let Some(mut artifact_use) = artifact_use.take() {
                artifact_use
                    .finish_not_started()
                    .map_err(|source| crate::BrokerError::Io {
                        path: checkout.root().to_path_buf(),
                        source,
                    })?;
            }
            let saved_ms = hit.duration_ms.unwrap_or(0);
            progress.report(&format!(
                "gate {} cached ({}, tree {}, source run {}, saved {}ms)",
                gate.name,
                hit.status.as_str(),
                short_tree_hash(&tree),
                hit.id,
                saved_ms
            ));
            if let Some(diagnostic) = database_write_admission(store, main_root) {
                progress.report(&format!(
                    "Warning: gate {} cache hit event unrecorded because {diagnostic}",
                    gate.name
                ));
            } else {
                crate::warn_unrecorded(
                    "record the gate cache hit event",
                    store.append_event(
                        crate::events::GATE_CACHED,
                        session_id,
                        Some(&crate::events::gate_cache_hit_payload(
                            &hit,
                            cached_failure_class(hit.status),
                            cache_provenance
                                .as_ref()
                                .expect("profile-backed cache lookup has provenance"),
                            shared_wait_ms,
                        )),
                    ),
                );
            }
            let failed = hit.status == GateStatus::Fail;
            outcomes.push(GateRunOutcome {
                gate: gate.name.clone(),
                run_id: Some(hit.id),
                tree_hash: tree.clone(),
                definition_hash: gate.definition_hash.clone(),
                cache_provenance: cache_provenance.clone(),
                resource_lease: None,
                managed_cache: None,
                broker_database: None,
                status: hit.status,
                failure_class: cached_failure_class(hit.status),
                cached: true,
                exit_code: hit.exit_code,
                duration_ms: hit.duration_ms,
                wait_duration_ms: Some(shared_wait_ms.unwrap_or_default()),
                first_output_ms: hit.first_output_ms,
                output_bytes: hit.output_bytes,
                log_path: hit.log_path,
                // Not executed now: today's load says nothing about the run
                // whose verdict is reused, so the cache hit reports none.
                environment: GateEnvironment::default(),
                host_fault: false,
                environment_text_test_failure: false,
            });
            if failed {
                break;
            }
            continue;
        }

        let mut artifact_use = artifact_use.expect("a cache miss has an artifact marker");

        // Cache: bypass is an execution choice, so record it only after the
        // storage admission check establishes that the gate can proceed.
        if cache_policy == CachePolicy::Bypass {
            crate::warn_unrecorded(
                "record the gate cache bypass event",
                store.append_event(
                    crate::events::GATE_CACHE_BYPASSED,
                    session_id,
                    Some(&crate::events::gate_cache_bypassed_payload(
                        &gate.name, &tree,
                    )),
                ),
            );
        }
        // Measurement only: one record per cacheable lookup that reused
        // nothing, so hits / (hits + misses) is computable. Like the bypass
        // record it waits for storage admission, so a gate refused before it
        // could run (and a refused database write) leaves no record, and a
        // failed write never fails the gate.
        if eligible {
            let reason = if profile_digest.is_some() {
                crate::events::GateCacheMissReason::NoReusableVerdict
            } else {
                crate::events::GateCacheMissReason::ProfileIncomplete
            };
            crate::warn_unrecorded(
                "record the gate cache miss event",
                store.append_event(
                    crate::events::GATE_CACHE_MISSED,
                    session_id,
                    Some(&crate::events::gate_cache_missed_payload(
                        &gate.name, &tree, reason,
                    )),
                ),
            );
        }

        // The selected volumes have been checked. Directory creation is best
        // effort as before; opening the owner lock, pidfile, or log reports an
        // actionable I/O error if a path became unavailable in the meantime.
        let _ = std::fs::create_dir_all(&log_dir);
        let _ = std::fs::create_dir_all(&run_dir);

        if gate.cost > 1 && !expensive_advisories_surfaced {
            expensive_advisories_surfaced = true;
            if let Some(session_id) = session_id
                && let Ok(advisories) = store.outstanding_advisories_for_session(session_id)
            {
                crate::warn_unrecorded(
                    "record advisory delivery",
                    store.record_advisories_shown(
                        &advisories,
                        crate::AdvisoryDeliverySurface::PreGate,
                    ),
                );
                for line in crate::advisories::session_notice_lines(&advisories) {
                    progress.report(&line);
                }
            }
        }

        let log_path = log_dir.join(format!(
            "{}-{}-{}.log",
            gate.name,
            &tree[..8.min(tree.len())],
            worker_id
        ));
        let owner_dir = run_dir.join("owners");
        // Resolved now, while this run's checkout exists: after a handoff the
        // admission waits run with no checkout, and the re-acquired one is the
        // same repository.
        let repository = git_origin_fingerprint(checkout);
        let checkout_root = checkout.root().to_path_buf();
        // A submit verification never waits inside its slot. One host-load
        // reading, then the owner locks and host resources are tried without
        // waiting; if any of them would wait, or the attempt failed in a way
        // the established path would retry or wait on, the slot is given back
        // and the waits below run with no slot held. Anything else (no
        // handoff, an immediate admission, or a refusal a gate with no wait
        // budget gets at once) takes the established path inside the slot.
        let mut yielded = false;
        let mut admitted_in_slot = None;
        if let Some(handoff) = slot_handoff {
            let probe = crate::phase_telemetry::span("gate_slot_admission_probe");
            // Which wait made the gate give its slot back, if any.
            let trigger = if crate::gate_admission::load_would_wait(gate, admission_host) {
                Some("load")
            } else {
                match GateOwnerLocks::try_acquire(
                    &owner_dir,
                    &gate.name,
                    &selection.owner_paths,
                    &gate_owner_holder_record(
                        &worker_id,
                        crate::clock::epoch_ms(),
                        gate_checkout_root.as_deref(),
                    ),
                ) {
                    Ok(None) => Some("owner_locks"),
                    // The established path would retry it with no bound but
                    // the deadline; never inside a slot.
                    Err(_) => Some("probe_error"),
                    Ok(Some(locks)) => match acquire_gate_resources_within(
                        gate,
                        &repository,
                        &checkout_root,
                        &tree,
                        &worker_id,
                        progress,
                        runtime.deadline,
                        runtime.storage.clone(),
                        Some(Duration::ZERO),
                    ) {
                        Ok(resources) => {
                            admitted_in_slot = Some((locks, resources));
                            None
                        }
                        // A gate with no wait budget is refused at once
                        // either way; keeping the slot keeps that unchanged.
                        Err(GateResourceRefusal::Contended(_)) => {
                            (gate.resource_wait_seconds > 0).then_some("resources")
                        }
                        Err(GateResourceRefusal::Failed(_)) => {
                            (gate.resource_wait_seconds > 0).then_some("probe_error")
                        }
                    },
                }
            };
            drop(probe);
            if let Some(trigger) = trigger {
                let _release = crate::phase_telemetry::span("gate_slot_release");
                crate::phase_telemetry::add_keyed(
                    "gate_slot_release_trigger",
                    trigger,
                    Duration::ZERO,
                );
                artifact_use
                    .finish_not_started()
                    .map_err(|source| crate::BrokerError::Io {
                        path: checkout_root.clone(),
                        source,
                    })?;
                progress.report(&format!(
                    "gate {} must wait ({trigger}); releasing its verification slot \
                     until host load, owner locks and host resources admit it",
                    gate.name
                ));
                handoff.release(store);
                yielded = true;
                checkout_released = true;
            }
        }
        // Errors after a release name the repository, never the checkout that
        // was given back (it may already belong to another submit).
        let error_root = if yielded {
            main_root.to_path_buf()
        } else {
            checkout_root.clone()
        };
        let mut requeues = 0;
        let (owner_locks, mut resource_runtime, reacquired) = 'admission: loop {
            if let Some((locks, resources)) = admitted_in_slot.take() {
                break 'admission (locks, resources, None);
            }
            let outside_slot =
                yielded.then(|| crate::phase_telemetry::span("gate_admission_wait_outside_slot"));
            // Before owner locks, leases and the timeout clock: see gate_admission.
            let load_admission = {
                let _span = crate::phase_telemetry::span("gate_load_admission");
                crate::gate_admission::admit_gate_with(gate, progress, admission_host)
            };
            if let crate::gate_admission::Admission::BoundReached {
                waited,
                last,
                threshold,
            } = load_admission
            {
                if early_verification {
                    break 'gates;
                }
                artifact_use
                    .finish_not_started()
                    .map_err(|source| crate::BrokerError::Io {
                        path: error_root.clone(),
                        source,
                    })?;
                let diagnostic = format!(
                    "host load stayed above its admission threshold for {}s: {}; retry after load falls",
                    waited.as_secs(),
                    crate::gate_admission::describe(last, threshold)
                );
                let wait_duration_ms = wait_started.elapsed().as_millis() as i64;
                let outcome = record_gate_preflight_resource_failure(
                    store,
                    GatePreflightResourceFailure {
                        gate,
                        tree: &tree,
                        session_id,
                        wait_duration_ms,
                        log_path: &log_path,
                        diagnostic: &diagnostic,
                        progress,
                    },
                )?;
                outcomes.push(outcome);
                break 'gates;
            }
            let owner_locks = {
                let _span = crate::phase_telemetry::span("gate_owner_lock_wait");
                GateOwnerLocks::acquire_bounded(
                    &owner_dir,
                    &gate.name,
                    &selection.owner_paths,
                    &gate_owner_holder_record(
                        &worker_id,
                        crate::clock::epoch_ms(),
                        // No checkout is this run's while it waits without a slot.
                        gate_checkout_root.as_deref().filter(|_| !yielded),
                    ),
                    heartbeat_interval(),
                    progress,
                    (main_root, session_id),
                    runtime.deadline,
                )
            };
            let owner_locks = match owner_locks {
                Ok(locks) => locks,
                Err(source)
                    if early_verification
                        && matches!(
                            source.kind(),
                            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                        ) =>
                {
                    break 'gates;
                }
                Err(source) if source.kind() == std::io::ErrorKind::TimedOut => {
                    artifact_use
                        .finish_not_started()
                        .map_err(|source| crate::BrokerError::Io {
                            path: error_root.clone(),
                            source,
                        })?;
                    outcomes.push(record_gate_preflight_resource_failure(store,GatePreflightResourceFailure {
                        gate,tree:&tree,session_id,wait_duration_ms:wait_started.elapsed().as_millis() as i64,
                        log_path:&log_path,diagnostic:"native gate admission deadline exhausted before command dispatch",progress,
                    })?);
                    break 'gates;
                }
                Err(source) => {
                    artifact_use.finish_not_started().map_err(|settlement| crate::BrokerError::Io {
                        path: error_root.clone(),
                        source: std::io::Error::new(
                            settlement.kind(),
                            format!("{source}; could not settle pre-dispatch artifact marker: {settlement}"),
                        ),
                    })?;
                    return Err(crate::BrokerError::Io {
                        path: owner_dir,
                        source,
                    }
                    .into());
                }
            };
            let resource_admission = {
                let _span = crate::phase_telemetry::span("gate_resource_admission");
                acquire_gate_resources(
                    gate,
                    &repository,
                    &checkout_root,
                    &tree,
                    &worker_id,
                    progress,
                    runtime.deadline,
                    runtime.storage.clone(),
                )
            };
            let mut resource_runtime = match resource_admission {
                Ok(runtime) => runtime,
                Err(message) => {
                    drop(owner_locks);
                    artifact_use
                        .finish_not_started()
                        .map_err(|source| crate::BrokerError::Io {
                            path: error_root.clone(),
                            source,
                        })?;
                    let diagnostic = format!("host resource acquisition failed: {message}");
                    let outcome = record_gate_preflight_resource_failure(
                        store,
                        GatePreflightResourceFailure {
                            gate,
                            tree: &tree,
                            session_id,
                            wait_duration_ms: wait_started.elapsed().as_millis() as i64,
                            log_path: &log_path,
                            diagnostic: &diagnostic,
                            progress,
                        },
                    )?;
                    outcomes.push(outcome);
                    break 'gates;
                }
            };
            drop(outside_slot);
            if !yielded {
                break 'admission (owner_locks, resource_runtime, None);
            }
            // Holding everything the gate waited for: take a slot again, ahead
            // of every new arrival, for at most the hold bound.
            let handoff = slot_handoff.expect("only a slot handoff yields");
            let reacquired = {
                let _span = crate::phase_telemetry::span("gate_slot_reacquire");
                let interval = resource_runtime
                    .as_ref()
                    .map_or_else(heartbeat_interval, GateResourceRuntime::renewal_interval);
                let mut next_renewal = Instant::now() + interval;
                let mut keepalive = || {
                    if Instant::now() < next_renewal {
                        return;
                    }
                    next_renewal = Instant::now() + interval;
                    if let Some(resources) = resource_runtime.as_mut() {
                        crate::warn_unrecorded(
                            "renew a gate's host resources while it waits for a verification slot",
                            resources.renew(),
                        );
                    }
                };
                handoff.reacquire(&mut keepalive)
            };
            match reacquired {
                Ok(Some(reacquired)) => {
                    break 'admission (owner_locks, resource_runtime, Some(reacquired));
                }
                Ok(None) => {
                    // No slot freed within the bound: hand the cache lease,
                    // host build units and owner locks on to whoever queues
                    // for them, and queue again (at the back of the FIFO).
                    let _span = crate::phase_telemetry::span("gate_resource_requeue");
                    release_gate_resources(&mut resource_runtime);
                    drop(owner_locks);
                    if requeues >= handoff.requeue_limit() {
                        // Bounded like an exhausted resource wait: defer the
                        // gate before it starts, retryable, with no verdict.
                        crate::phase_telemetry::add(
                            "gate_slot_wait_requeue_limit_reached",
                            Duration::ZERO,
                        );
                        artifact_use.finish_not_started().map_err(|source| {
                            crate::BrokerError::Io {
                                path: error_root.clone(),
                                source,
                            }
                        })?;
                        let diagnostic = format!(
                            "no verification slot freed while the gate held its host resources, \
                             {} time(s); retry when fewer long gates are running",
                            requeues + 1
                        );
                        let outcome = record_gate_preflight_resource_failure(
                            store,
                            GatePreflightResourceFailure {
                                gate,
                                tree: &tree,
                                session_id,
                                wait_duration_ms: wait_started.elapsed().as_millis() as i64,
                                log_path: &log_path,
                                diagnostic: &diagnostic,
                                progress,
                            },
                        )?;
                        outcomes.push(outcome);
                        break 'gates;
                    }
                    requeues += 1;
                    crate::phase_telemetry::add("gate_slot_wait_requeues", Duration::ZERO);
                    progress.report(&format!(
                        "gate {} found no free verification slot within {}s; \
                         handing its host resources on and queueing for them again",
                        gate.name,
                        SLOT_WAIT_WHILE_HOLDING_ADMISSION.as_secs()
                    ));
                    continue 'admission;
                }
                Err(error) => {
                    release_gate_resources(&mut resource_runtime);
                    return Err(error);
                }
            }
        };
        if let Some(reacquired) = reacquired {
            checkout_released = false;
            // The same commit, freshly materialized: the tree every earlier
            // step judged must be the tree that runs.
            let same_tree = reacquired
                .working_tree_hash_observation_for_fresh_checkout()
                .result
                .map(|observed| observed == tree);
            if !matches!(same_tree, Ok(true)) {
                release_gate_resources(&mut resource_runtime);
                let detail = match same_tree {
                    Err(error) => format!("its tree could not be hashed: {error}"),
                    _ => "its tree differs from the tree that was admitted".into(),
                };
                return Err(crate::BrokerError::Io {
                    path: reacquired.root().to_path_buf(),
                    source: std::io::Error::other(format!(
                        "re-acquired verification checkout refused: {detail}"
                    )),
                }
                .into());
            }
            // Confirm the lease is still this run's before it executes.
            if let Some(Err(error)) = resource_runtime.as_mut().map(GateResourceRuntime::renew) {
                release_gate_resources(&mut resource_runtime);
                drop(owner_locks);
                handed_off_checkout = Some(reacquired);
                outcomes.push(record_gate_preflight_resource_failure(
                    store,
                    GatePreflightResourceFailure {
                        gate,
                        tree: &tree,
                        session_id,
                        wait_duration_ms: wait_started.elapsed().as_millis() as i64,
                        log_path: &log_path,
                        diagnostic: &format!(
                            "host resource lease lapsed while waiting for a verification slot: {error}"
                        ),
                        progress,
                    },
                )?);
                break;
            }
            gate_checkout_root = std::fs::canonicalize(reacquired.root()).ok();
            crate::warn_unrecorded(
                "record the gate owner lock holder after a slot handoff",
                owner_locks.record_holder(&gate_owner_holder_record(
                    &worker_id,
                    crate::clock::epoch_ms(),
                    gate_checkout_root.as_deref(),
                )),
            );
            artifact_use = match begin_gate_artifact_use(
                store,
                main_root,
                &reacquired,
                session_id,
                runtime.deadline,
            ) {
                Ok(marker) => marker,
                Err(error) => {
                    release_gate_resources(&mut resource_runtime);
                    return Err(error);
                }
            };
            handed_off_checkout = Some(reacquired);
            progress.report(&format!(
                "gate {} re-acquired a verification slot",
                gate.name
            ));
        }
        let checkout = handed_off_checkout.as_ref().unwrap_or(original_checkout);
        let resource_provenance = resource_runtime
            .as_ref()
            .map(|runtime| GateResourceProvenance {
                lease_id: runtime.grant.lease.lease_id.clone(),
                generation: runtime.grant.lease.generation,
                expires_at: runtime.grant.lease.expires_at,
                allocations: runtime.grant.lease.allocations.clone(),
            });
        // The key the lease was taken under, so the cache directory and its
        // lease always name the same cache.
        let mut managed_cache_runtime = match prepare_managed_gate_cache(
            gate.managed_cache.as_ref(),
            &repository,
            checkout,
            progress,
            &gate.name,
            runtime.storage.clone(),
        ) {
            Ok(runtime) => runtime,
            Err(error) => {
                let message = format!("managed cache preparation failed: {error}");
                let message = match artifact_use.finish_not_started() {
                    Ok(()) => message,
                    Err(settlement_error) => format!(
                        "{message}; pre-dispatch artifact-use marker remains unknown: {settlement_error}"
                    ),
                };
                crate::warn_unrecorded(
                    "write the gate environment error log",
                    std::fs::write(&log_path, format!("aethyme {message}\n")),
                );
                progress.report(&format!("gate {} environment error: {message}", gate.name));
                if let Some(runtime) = resource_runtime.as_mut() {
                    crate::warn_unrecorded(
                        "release the gate's host resource lease",
                        runtime.release(),
                    );
                }
                drop(owner_locks);
                let log_path = preserve_failed_gate_log(&log_path, GateStatus::Error);
                let run_id = store.record_gate_result(&NewGateResult {
                    gate_name: gate.name.clone(),
                    tree_hash: tree.clone(),
                    definition_hash: gate.definition_hash.clone(),
                    status: GateStatus::Error,
                    failure_class: Some(GateFailureClass::Environment),
                    exit_code: None,
                    duration_ms: Some(0),
                    wait_duration_ms: Some(wait_started.elapsed().as_millis() as i64),
                    first_output_ms: None,
                    output_bytes: Some(0),
                    log_path: Some(log_path.to_string_lossy().into_owned()),
                    session_id,
                })?;
                outcomes.push(GateRunOutcome {
                    gate: gate.name.clone(),
                    run_id: Some(run_id),
                    tree_hash: tree.clone(),
                    definition_hash: gate.definition_hash.clone(),
                    cache_provenance: None,
                    resource_lease: resource_provenance,
                    managed_cache: None,
                    broker_database: None,
                    status: GateStatus::Error,
                    failure_class: Some(GateFailureClass::Environment),
                    cached: false,
                    exit_code: None,
                    duration_ms: Some(0),
                    wait_duration_ms: Some(wait_started.elapsed().as_millis() as i64),
                    first_output_ms: None,
                    output_bytes: Some(0),
                    log_path: Some(log_path.to_string_lossy().into_owned()),
                    environment: GateEnvironment::default(),
                    // The managed cache could not be prepared: the command
                    // never ran.
                    host_fault: true,
                    environment_text_test_failure: false,
                });
                break;
            }
        };
        let wait_duration_ms = wait_started.elapsed().as_millis() as i64;
        progress.report(&format!(
            "gate {} started (cost {}, tree {})",
            gate.name,
            gate.cost,
            short_tree_hash(&tree)
        ));
        // Sampled once, here, and handed to the headroom check so the free
        // space recorded is the free space the gate was admitted on. The
        // checkout stands in for its repository: a gate checkout lies under
        // the temporary directory exactly when its repository does, because
        // durable host state is withheld from throwaway repositories.
        let available =
            crate::disk_headroom::available_headroom_for(checkout.root(), checkout.root());
        let mut environment = GateEnvironment {
            load_avg_1m_start: load_average_1m(),
            load_avg_1m_end: None,
            cpu_count: logical_cpu_count(),
            free_disk_bytes_start: available
                .and_then(|headroom| i64::try_from(headroom.bytes).ok()),
            free_disk_bytes_end: None,
        };
        let mut timeout_seconds = crate::gate_admission::timeout_seconds_for_load(
            gate.timeout_seconds,
            gate.cost,
            gate.max_load_per_cpu,
            environment.load_avg_1m_start,
            environment.cpu_count,
        );
        if let Some(deadline) = runtime.deadline {
            let remaining = deadline.saturating_duration_since(Instant::now()).as_secs();
            if remaining == 0 {
                if let Some(resource) = resource_runtime.as_mut() {
                    crate::warn_unrecorded(
                        "release expired native gate resources",
                        resource.release(),
                    );
                }
                let diagnostic = match artifact_use.finish_not_started() {
                    Ok(()) => "native gate allowance exhausted before command dispatch".to_owned(),
                    Err(error) => format!(
                        "native gate allowance exhausted before command dispatch; artifact-use marker remains unknown: {error}"
                    ),
                };
                outcomes.push(record_gate_preflight_resource_failure(
                    store,
                    GatePreflightResourceFailure {
                        gate,
                        tree: &tree,
                        session_id,
                        wait_duration_ms: wait_started.elapsed().as_millis() as i64,
                        log_path: &log_path,
                        diagnostic: &diagnostic,
                        progress,
                    },
                )?);
                break;
            }
            timeout_seconds = Some(timeout_seconds.unwrap_or(remaining).min(remaining));
        }
        let started = Instant::now();
        let broker_database = std::cell::OnceCell::new();
        let command_process_group = std::sync::atomic::AtomicI32::new(0);
        let run_labels =
            crate::gate_debris::GateRunLabels::new(&gate.name, session_id, &repository);
        let command_span = crate::phase_telemetry::span("gate_command_execution");
        let status = run_gate_command(
            &gate.command,
            GateCommandContext {
                cwd: checkout.root(),
                comparison_base: runtime.comparison_base,
                available_bytes: available.map(|headroom| headroom.bytes),
                available_inodes: available.and_then(|headroom| headroom.inodes),
                environment: &environment,
                log_path: &log_path,
                run_dir: &run_dir,
                session_id,
                gate_name: &gate.name,
                content_gate_v1: gate.content_gate_v1,
                tree: &tree,
                worker_id: &worker_id,
                owner_paths: &selection.owner_paths,
                subprocess_path: subprocess_path.as_deref(),
                configured_timeout_seconds: gate.timeout_seconds,
                timeout_seconds,
                absolute_deadline: runtime.deadline,
                started,
                progress,
                resources: resource_runtime.as_ref(),
                managed_cache: managed_cache_runtime.as_ref(),
                broker_database: &broker_database,
                command_process_group: Some(&command_process_group),
                run_labels: &run_labels,
            },
            &mut artifact_use,
        );
        drop(command_span);
        let writers_quiescent = gate_process_group_absent(
            command_process_group.load(std::sync::atomic::Ordering::Acquire),
        );
        if let Some(cache) = managed_cache_runtime.as_mut() {
            let usage_after = writers_quiescent
                .then(|| directory_usage(&cache.directory).ok())
                .flatten();
            cache.provenance.bytes_after = usage_after.map(|usage| usage.bytes);
            cache.provenance.inodes_after = usage_after.map(|usage| usage.inodes);
            // What this build rebuilt of what a prune removed; a writer still
            // running leaves the record for the next gate.
            if writers_quiescent {
                count_units_rebuilt_after_prune(&cache.directory);
            }
        }
        let release_error = match resource_runtime.as_mut() {
            Some(runtime) => runtime.finish(writers_quiescent),
            None if !writers_quiescent => {
                Some("gate writer cleanup could not be confirmed".to_string())
            }
            None => None,
        };
        drop(owner_locks);
        let duration_ms = started.elapsed().as_millis() as i64;
        environment.load_avg_1m_end = load_average_1m();
        let status = match (status, release_error) {
            (Ok(mut outcome), release_error) => {
                outcome.resource_error = match (outcome.resource_error.take(), release_error) {
                    (Some(existing), Some(release)) => Some(format!("{existing}; {release}")),
                    (Some(existing), None) => Some(existing),
                    (None, release) => release,
                };
                Ok(outcome)
            }
            // A failed spawn or wait is normally an environment error, but a
            // simultaneous release failure is the more urgent invariant: the
            // host bundle may still be owned and must be reconciled as such.
            (Err(_), Some(release_error)) => Ok(GateCommandOutcome {
                exit_code: None,
                timed_out: false,
                resource_error: Some(release_error),
                capture_error: None,
                first_output_ms: None,
                output_bytes: 0,
            }),
            (Err(error), None) => Err(error),
        };
        let first_output_ms = status
            .as_ref()
            .ok()
            .and_then(|outcome| outcome.first_output_ms);
        let output_bytes = status
            .as_ref()
            .ok()
            .map(|outcome| i64::try_from(outcome.output_bytes).unwrap_or(i64::MAX));
        let timed_out = status.as_ref().is_ok_and(|outcome| outcome.timed_out);
        let mut host_fault = observed_host_fault(&status, &log_path);
        let has_capture_or_resource_error = status.as_ref().is_ok_and(|outcome| {
            outcome.capture_error.is_some() || outcome.resource_error.is_some()
        });
        // A deadline kill is the host's fault only the first time. A change
        // that hangs times out on every run of its tree, and deferring each one
        // would ask the agent to resubmit unchanged code forever.
        if !early_verification && host_fault && timed_out && !has_capture_or_resource_error {
            let earlier_timeouts = if gate.cache {
                store.gate_timeouts_for_execution_profile(
                    &gate.name,
                    &tree,
                    &gate.definition_hash,
                    profile.and_then(crate::gate_profile::ExecutionProfile::digest),
                )?
            } else {
                store.gate_timeouts_for_tree(&gate.name, &tree, &gate.definition_hash)?
            };
            if earlier_timeouts > 0 {
                host_fault = false;
                crate::warn_unrecorded(
                    "note a repeated timeout in the gate log",
                    append_gate_log(
                        &log_path,
                        "aethyme: this gate also timed out on an earlier run of the same tree; \
                         treating the timeout as a verdict on the change\n",
                    ),
                );
            }
        }
        let GateClassification {
            status: mut gate_status,
            mut failure_class,
            exit_code,
            environment_text_test_failure,
        } = classify_gate_run(&gate.command, &log_path, status);
        if progress.early_verification_cancelled() == Some(true)
            || (early_verification && timed_out)
        {
            gate_status = GateStatus::Cancelled;
            failure_class = None;
            host_fault = false;
        }
        // Admission checked the disk before the command started; a build can
        // still fill it while running, and what fails then is the host, not
        // the change. Read again, and only for a failure the broker has not
        // already attributed to the host (#288).
        if !matches!(gate_status, GateStatus::Pass | GateStatus::Cancelled) && !host_fault {
            let available_end =
                crate::disk_headroom::available_headroom_for(checkout.root(), checkout.root());
            environment.free_disk_bytes_end =
                available_end.and_then(|headroom| i64::try_from(headroom.bytes).ok());
            if let Some(note) = starved_after_start(available_end) {
                host_fault = true;
                gate_status = GateStatus::Error;
                failure_class = Some(GateFailureClass::ResourceContention);
                crate::warn_unrecorded(
                    "note post-start disk starvation in the gate log",
                    append_gate_log(&log_path, &note),
                );
            }
        }
        // Cancellation and host starvation above outrank the summary.
        let environment_text_test_failure =
            environment_text_test_failure && gate_status == GateStatus::Fail;
        // Classification reads the log in place, so the rename waits until
        // after it. A failing log then moves aside: the generic name is keyed
        // on (gate, tree, worker), so a re-run against an unchanged tree lands
        // on the identical path and would erase the failure it just
        // contradicted.
        let log_path = preserve_failed_gate_log(&log_path, gate_status);
        progress.report(&format!(
            "gate {} {} in {}s (tree {}){}",
            gate.name,
            gate_status.as_str(),
            started.elapsed().as_secs(),
            short_tree_hash(&tree),
            environment
                .load_avg_1m_end
                .map(|load| format!(" at load 1m {load:.1}{}", cpu_suffix(&environment)))
                .unwrap_or_default()
        ));
        // Only passing early runs enter the reusable cache. Record other
        // outcomes without a cache identity so they cannot shadow an ordinary
        // verdict or be mistaken for a foreground timeout on this profile.
        let reusable_profile = cache_provenance
            .as_ref()
            .filter(|_| !early_verification || gate_status == GateStatus::Pass);
        let cache_bypass_reason = test_failure_cache_bypass_reason(
            environment_text_test_failure,
            early_verification,
            gate.cache,
            gate_status,
            failure_class,
            &log_path,
        );
        if environment_text_test_failure {
            crate::phase_telemetry::add("gate_environment_text_test_failure", Duration::ZERO);
        }
        let run_id = store.record_gate_result_with_execution_profile_and_cache_bypass(
            &NewGateResult {
                gate_name: gate.name.clone(),
                tree_hash: tree.clone(),
                definition_hash: gate.definition_hash.clone(),
                status: gate_status,
                failure_class,
                exit_code,
                duration_ms: Some(duration_ms),
                wait_duration_ms: Some(wait_duration_ms),
                first_output_ms,
                output_bytes,
                log_path: Some(log_path.to_string_lossy().into_owned()),
                session_id,
            },
            &environment,
            reusable_profile,
            cache_bypass_reason,
        )?;
        drop(verdict_claim);
        let failed = gate_status != GateStatus::Pass;
        outcomes.push(GateRunOutcome {
            gate: gate.name.clone(),
            run_id: Some(run_id),
            tree_hash: tree.clone(),
            definition_hash: gate.definition_hash.clone(),
            cache_provenance: cache_provenance.clone(),
            resource_lease: resource_provenance,
            managed_cache: managed_cache_runtime.map(|runtime| runtime.provenance),
            broker_database: broker_database.into_inner(),
            status: gate_status,
            failure_class,
            cached: false,
            exit_code,
            duration_ms: Some(duration_ms),
            wait_duration_ms: Some(wait_duration_ms),
            first_output_ms,
            output_bytes,
            log_path: Some(log_path.to_string_lossy().into_owned()),
            environment,
            host_fault,
            environment_text_test_failure,
        });
        if failed {
            break;
        }
    }
    if !early_verification {
        if checkout_released {
            // A run that gave its slot back and did not get one again has no
            // checkout of its own left; the base it settles against is the
            // repository's, so read it from the main checkout.
            match GitRepo::discover(main_root) {
                Ok(repository) => {
                    crate::base_incidents::settle_after_gate_runs(store, &repository, &outcomes)
                }
                Err(error) => {
                    eprintln!(
                        "[base-failure] Cannot open the repository to settle incidents: {error}"
                    )
                }
            }
        } else {
            let checkout = handed_off_checkout.as_ref().unwrap_or(original_checkout);
            crate::base_incidents::settle_after_gate_runs(store, checkout, &outcomes);
        }
    }
    Ok(outcomes)
}

/// Persist a broker-observed resource refusal that happened before a gate
/// command could start. Such rows are auditable but never reusable as verdicts.
struct GatePreflightResourceFailure<'a> {
    gate: &'a Gate,
    tree: &'a str,
    session_id: Option<i64>,
    wait_duration_ms: i64,
    log_path: &'a Path,
    diagnostic: &'a str,
    progress: &'a dyn GateProgressSink,
}

fn record_gate_preflight_resource_failure(
    store: &mut BrokerStore,
    failure: GatePreflightResourceFailure<'_>,
) -> Result<GateRunOutcome, crate::broker::BrokerOpError> {
    let GatePreflightResourceFailure {
        gate,
        tree,
        session_id,
        wait_duration_ms,
        log_path,
        diagnostic,
        progress,
    } = failure;
    let message = format!("aethyme: gate {} did not start: {diagnostic}\n", gate.name);
    crate::warn_unrecorded(
        "write the gate preflight resource diagnostic",
        std::fs::write(log_path, message),
    );
    progress.report(&format!("gate {} could not start: {diagnostic}", gate.name));
    let log_path = preserve_failed_gate_log(log_path, GateStatus::Error);
    let run_id = store.record_gate_result(&NewGateResult {
        gate_name: gate.name.clone(),
        tree_hash: tree.to_string(),
        definition_hash: gate.definition_hash.clone(),
        status: GateStatus::Error,
        failure_class: Some(GateFailureClass::ResourceContention),
        exit_code: None,
        duration_ms: Some(0),
        wait_duration_ms: Some(wait_duration_ms),
        first_output_ms: None,
        output_bytes: Some(0),
        log_path: Some(log_path.to_string_lossy().into_owned()),
        session_id,
    })?;
    Ok(GateRunOutcome {
        gate: gate.name.clone(),
        run_id: Some(run_id),
        tree_hash: tree.to_string(),
        definition_hash: gate.definition_hash.clone(),
        cache_provenance: None,
        resource_lease: None,
        managed_cache: None,
        broker_database: None,
        status: GateStatus::Error,
        failure_class: Some(GateFailureClass::ResourceContention),
        cached: false,
        exit_code: None,
        duration_ms: Some(0),
        wait_duration_ms: Some(wait_duration_ms),
        first_output_ms: None,
        output_bytes: Some(0),
        log_path: Some(log_path.to_string_lossy().into_owned()),
        environment: GateEnvironment::default(),
        host_fault: true,
        environment_text_test_failure: false,
    })
}

/// Return an in-memory storage refusal without creating a gate log or pidfile.
/// Persist its bounded database row only when the independent DB probe passed;
/// the result is a host fault, not a gate verdict.
fn gate_storage_resource_failure(
    store: &mut BrokerStore,
    gate: &Gate,
    tree: &str,
    session_id: Option<i64>,
    diagnostic: &str,
    database_refusal: Option<&str>,
    progress: &dyn GateProgressSink,
) -> Result<GateRunOutcome, crate::broker::BrokerOpError> {
    progress.report(&format!("gate {} could not start: {diagnostic}", gate.name));
    let run_id = if let Some(database_refusal) = database_refusal {
        progress.report(&format!(
            "Warning: gate {} storage refusal is unrecorded because {database_refusal}",
            gate.name
        ));
        None
    } else {
        Some(store.record_gate_result(&NewGateResult {
            gate_name: gate.name.clone(),
            tree_hash: tree.to_string(),
            definition_hash: gate.definition_hash.clone(),
            status: GateStatus::Error,
            failure_class: Some(GateFailureClass::ResourceContention),
            exit_code: None,
            duration_ms: Some(0),
            wait_duration_ms: Some(0),
            first_output_ms: None,
            output_bytes: None,
            log_path: None,
            session_id,
        })?)
    };
    Ok(GateRunOutcome {
        gate: gate.name.clone(),
        run_id,
        tree_hash: tree.to_string(),
        definition_hash: gate.definition_hash.clone(),
        cache_provenance: None,
        resource_lease: None,
        managed_cache: None,
        broker_database: None,
        status: GateStatus::Error,
        failure_class: Some(GateFailureClass::ResourceContention),
        cached: false,
        exit_code: None,
        duration_ms: Some(0),
        wait_duration_ms: Some(0),
        first_output_ms: None,
        output_bytes: None,
        log_path: None,
        environment: GateEnvironment::default(),
        host_fault: true,
        environment_text_test_failure: false,
    })
}

/// The gate-log note for a failing gate that ended with free disk or free
/// inodes below the floor a gate is admitted on, or `None` when the reading is
/// unknown or above both floors. Such a failure is recorded as resource
/// contention: never cached as a verdict, and a submission defers on it
/// instead of rejecting.
fn starved_after_start(
    available_end: Option<crate::disk_headroom::DiskHeadroom>,
) -> Option<String> {
    let available = available_end?;
    let mut shortfalls = Vec::new();
    if available.bytes < crate::DEFAULT_GATE_HEADROOM_BYTES {
        shortfalls.push(format!(
            "free disk fell to {}, below the {} a gate is admitted on",
            crate::disk_headroom::format_gibibytes(available.bytes),
            crate::disk_headroom::format_gibibytes(crate::DEFAULT_GATE_HEADROOM_BYTES),
        ));
    }
    if let Some(inodes) = available.inodes
        && inodes < crate::disk_headroom::MIN_GATE_HEADROOM_INODES
    {
        shortfalls.push(format!(
            "free inodes fell to {inodes}, below the {} a gate is admitted on",
            crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
        ));
    }
    (!shortfalls.is_empty()).then(|| {
        format!(
            "aethyme: {} while this gate ran; the failure is host starvation, not a verdict on \
             the change. Free space (`aethyme broker gc plan`) and run the gate again\n",
            shortfalls.join(" and "),
        )
    })
}

fn short_tree_hash(tree_hash: &str) -> &str {
    &tree_hash[..12.min(tree_hash.len())]
}

struct GateClassification {
    status: GateStatus,
    failure_class: Option<GateFailureClass>,
    exit_code: Option<i64>,
    /// Decided once, here, so recording never depends on reading the log again.
    environment_text_test_failure: bool,
}

/// Classify a run, and settle environment text in the log of a vitest run.
///
/// Only an ordinary exit 1, the code vitest fails with, that would be an
/// environment error is looked at, so every other fault keeps its class.
fn classify_gate_run(
    command: &str,
    log_path: &Path,
    status: Result<GateCommandOutcome, std::io::Error>,
) -> GateClassification {
    let ordinary_failure = status.as_ref().is_ok_and(|outcome| {
        outcome.exit_code == Some(1)
            && !outcome.timed_out
            && outcome.resource_error.is_none()
            && outcome.capture_error.is_none()
    });
    let (status, failure_class, exit_code) = classify_gate_result(command, log_path, status);
    let environment_text_test_failure =
        ordinary_failure && failure_class == Some(GateFailureClass::Environment) && {
            let _span = crate::phase_telemetry::span("gate_vitest_summary_parse");
            vitest_summary::complete_failure(log_path)
        };
    let (status, failure_class) = if environment_text_test_failure {
        (GateStatus::Fail, Some(GateFailureClass::TestFailure))
    } else {
        (status, failure_class)
    };
    GateClassification {
        status,
        failure_class,
        exit_code,
        environment_text_test_failure,
    }
}

fn classify_gate_result(
    command: &str,
    log_path: &Path,
    status: Result<GateCommandOutcome, std::io::Error>,
) -> (GateStatus, Option<GateFailureClass>, Option<i64>) {
    match status {
        Ok(GateCommandOutcome {
            timed_out: true,
            exit_code,
            resource_error: None,
            ..
        }) => (
            GateStatus::Error,
            Some(GateFailureClass::Timeout),
            exit_code.map(i64::from),
        ),
        Ok(GateCommandOutcome {
            capture_error: Some(_),
            resource_error: None,
            exit_code,
            ..
        }) => (
            GateStatus::Error,
            Some(GateFailureClass::Environment),
            exit_code.map(i64::from),
        ),
        Ok(GateCommandOutcome {
            exit_code,
            resource_error: Some(error),
            ..
        }) => {
            let _ = append_gate_log(log_path, &format!("aethyme host resource error: {error}\n"));
            (
                GateStatus::Error,
                Some(GateFailureClass::ResourceContention),
                exit_code.map(i64::from),
            )
        }
        Ok(GateCommandOutcome {
            exit_code: Some(0),
            resource_error: None,
            ..
        }) => (GateStatus::Pass, None, Some(0)),
        Ok(GateCommandOutcome {
            exit_code: Some(code),
            resource_error: None,
            ..
        }) if code == 124 => (
            GateStatus::Error,
            Some(GateFailureClass::Timeout),
            Some(code as i64),
        ),
        Ok(GateCommandOutcome {
            exit_code: Some(code),
            resource_error: None,
            ..
        }) if is_resource_contention_error(command, log_path) => (
            GateStatus::Error,
            Some(GateFailureClass::ResourceContention),
            Some(code as i64),
        ),
        Ok(GateCommandOutcome {
            exit_code: Some(code),
            resource_error: None,
            ..
        }) if code == 126
            && !has_environment_error_diagnostic(log_path)
            && complete_tap_failure(log_path) =>
        {
            (
                GateStatus::Fail,
                Some(GateFailureClass::TestFailure),
                Some(code as i64),
            )
        }
        Ok(GateCommandOutcome {
            exit_code: Some(code),
            resource_error: None,
            ..
        }) if is_environment_error(code, log_path) => (
            GateStatus::Error,
            Some(GateFailureClass::Environment),
            Some(code as i64),
        ),
        Ok(GateCommandOutcome {
            exit_code: Some(code),
            resource_error: None,
            ..
        }) if is_build_failure(command, log_path) => (
            GateStatus::Fail,
            Some(GateFailureClass::BuildFailure),
            Some(code as i64),
        ),
        Ok(GateCommandOutcome {
            exit_code: Some(code),
            resource_error: None,
            ..
        }) => (
            GateStatus::Fail,
            Some(GateFailureClass::TestFailure),
            Some(code as i64),
        ),
        // Killed by a signal (cancellation, OOM, operator kill): not a
        // verdict on the code. Recording a conclusive fail here poisons
        // the tree-hash cache — if the same tree recurs, the cached
        // "fail" rejects a submission without ever running the gate.
        Ok(GateCommandOutcome {
            exit_code: None,
            resource_error: None,
            ..
        }) => (GateStatus::Cancelled, None, None),
        // The gate never started, so nothing wrote to the log and the only
        // account of why is `error` itself. Discarding it is what made #167's
        // headroom refusal unreachable: the message was composed, returned,
        // and dropped, leaving an operator with an empty log and a verdict
        // that named no cause. `write_gate_diagnostic` rather than
        // `append_gate_log` because the refusal is raised *before* the log
        // file is created, so an append-only write would lose the same message
        // a second time.
        Err(error) => {
            let class = match error.kind() {
                // Not a different condition from the `resource_error` arm
                // above, just one detected early enough to refuse instead of
                // letting the build discover it as link failures.
                std::io::ErrorKind::StorageFull => GateFailureClass::ResourceContention,
                _ => GateFailureClass::Environment,
            };
            let what = if error
                .get_ref()
                .is_some_and(|inner| inner.is::<HostBrokerDatabaseChanged>())
            {
                "invalidated this gate"
            } else {
                "could not start this gate"
            };
            let _ = write_gate_diagnostic(log_path, &format!("aethyme {what}: {error}\n"));
            (GateStatus::Error, Some(class), None)
        }
    }
}

fn cached_failure_class(status: GateStatus) -> Option<GateFailureClass> {
    match status {
        GateStatus::Fail => Some(GateFailureClass::CachedPriorFail),
        _ => None,
    }
}

const TIMEOUT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON: &str =
    "test output contained timeout text; rerun instead of reusing this failure";

const ENVIRONMENT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON: &str =
    "test failure log contained environment error text; rerun instead of reusing this failure";

/// Why this completed test failure must not satisfy a later cache lookup.
///
/// With environment text in the log the tests did fail, but an environment
/// problem may be why, so the row is cleared whatever the gate's cache
/// setting: advisory readers of uncleared failures do not know that setting.
fn test_failure_cache_bypass_reason(
    environment_text_test_failure: bool,
    early_verification: bool,
    cache_enabled: bool,
    status: GateStatus,
    failure_class: Option<GateFailureClass>,
    log_path: &Path,
) -> Option<&'static str> {
    if environment_text_test_failure {
        return Some(ENVIRONMENT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON);
    }
    (!early_verification
        && should_bypass_timeout_text_test_failure_cache(
            cache_enabled,
            status,
            failure_class,
            log_path,
        ))
    .then_some(TIMEOUT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON)
}

fn should_bypass_timeout_text_test_failure_cache(
    cache_enabled: bool,
    status: GateStatus,
    failure_class: Option<GateFailureClass>,
    log_path: &Path,
) -> bool {
    if !cache_enabled
        || status != GateStatus::Fail
        || failure_class != Some(GateFailureClass::TestFailure)
        || !bounded_log::has_test_timeout_text(log_path)
    {
        return false;
    }
    true
}

fn is_resource_contention_error(command: &str, log_path: &Path) -> bool {
    // Storage exhaustion is never a verdict on the diff, and it does not depend
    // on which command hit it or where in the tree it surfaced. Checking it
    // before the cargo split is the whole point: a cargo gate whose *test* ran
    // out of space -- not its build -- leaves no `target/` context, so the
    // cargo branch below returned false and the run fell through to
    // `TestFailure`. That records a conclusive `Fail`, which the tree-hash
    // cache then replays on every resubmission of the same tree, so a full disk
    // condemns the very change that would free it (#222).
    if log_contains_any(log_path, &["no space left on device"]) {
        return true;
    }
    if !command_mentions_cargo(command) {
        return log_contains_any(
            log_path,
            &[
                "database is locked",
                "resource busy",
                "resource temporarily unavailable",
                "text file busy",
                "too many open files",
                "no space left on device",
            ],
        );
    }
    let Ok(log) = std::fs::read(log_path) else {
        return false;
    };
    let lower = String::from_utf8_lossy(&log).to_ascii_lowercase();
    let target_context = lower.contains(".fingerprint")
        || lower.contains("target/debug")
        || lower.contains("target/release")
        || lower.contains(".rlib")
        || lower.contains("build directory");
    if !target_context {
        return false;
    }

    const INFRA_PATTERNS: &[&str] = &[
        "extern location",
        "no such file or directory",
        "failed to lock",
        "failed to acquire",
        "failed to rename",
        "failed to remove",
        "failed to write",
        "file exists",
        "resource busy",
        "text file busy",
    ];
    INFRA_PATTERNS.iter().any(|pattern| lower.contains(pattern))
}

/// Completed TAP failure evidence can disambiguate shell exit 126. This never
/// creates a pass, and explicit timeout, resource and capture failures take
/// precedence. Partial, contradictory or oversized reports remain inconclusive.
fn complete_tap_failure(log_path: &Path) -> bool {
    use std::io::Read;

    let Ok(file) = std::fs::File::open(log_path) else {
        return false;
    };
    let mut bytes = Vec::new();
    if file
        .take(bounded_log::MAX_LOG_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > bounded_log::MAX_LOG_BYTES
    {
        return false;
    }
    let Ok(log) = std::str::from_utf8(&bytes) else {
        return false;
    };
    tap_failure_report(log)
}

fn tap_failure_report(log: &str) -> bool {
    let mut header = false;
    let mut plan = None;
    let mut points = 0_u64;
    let mut failed_point = false;
    let mut summary_started = false;
    let mut summary_metadata = [false; 2];
    let mut counts = [None; 6];
    for line in log.lines() {
        if line.trim_start().starts_with("Bail out!") {
            return false;
        }
        if line.starts_with("TAP version ") {
            if header || !matches!(line, "TAP version 13" | "TAP version 14") {
                return false;
            }
            header = true;
            continue;
        }
        if !header {
            if !line.is_empty() {
                return false;
            }
            continue;
        }
        if let Some(value) = line.strip_prefix("1..") {
            let Ok(count) = value.parse::<u64>() else {
                return false;
            };
            if summary_started || count == 0 || plan.replace(count).is_some() {
                return false;
            }
        } else if let Some((failed, rest)) = line
            .strip_prefix("not ok ")
            .map(|rest| (true, rest))
            .or_else(|| line.strip_prefix("ok ").map(|rest| (false, rest)))
        {
            let Some(number) = rest
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<u64>().ok())
            else {
                return false;
            };
            if summary_started || points.checked_add(1) != Some(number) {
                return false;
            }
            points = number;
            let directive = rest
                .split_once('#')
                .map(|(_, tail)| tail.trim_start().to_ascii_uppercase());
            failed_point |= failed
                && !directive
                    .as_deref()
                    .is_some_and(|tail| tail.starts_with("TODO") || tail.starts_with("SKIP"));
        } else if let Some(rest) = line.strip_prefix("# ") {
            let mut recognized = false;
            for (index, name) in ["tests", "pass", "fail", "cancelled", "skipped", "todo"]
                .iter()
                .enumerate()
            {
                if let Some(value) = rest
                    .strip_prefix(name)
                    .and_then(|value| value.strip_prefix(' '))
                {
                    recognized = true;
                    if plan != Some(points) || points == 0 {
                        return false;
                    }
                    summary_started = true;
                    let Ok(count) = value.parse::<u64>() else {
                        return false;
                    };
                    if counts[index].replace(count).is_some() {
                        return false;
                    }
                }
            }
            if summary_started && !recognized {
                let metadata = rest
                    .strip_prefix("suites ")
                    .and_then(|n| n.parse::<u64>().ok())
                    .map(|_| 0)
                    .or_else(|| {
                        rest.strip_prefix("duration_ms ")
                            .and_then(|n| n.parse::<f64>().ok())
                            .filter(|n| n.is_finite() && *n >= 0.0)
                            .map(|_| 1)
                    });
                let Some(index) = metadata else {
                    return false;
                };
                if std::mem::replace(&mut summary_metadata[index], true) {
                    return false;
                }
            }
        } else if !line.is_empty() && (summary_started || !line.starts_with([' ', '\t'])) {
            return false;
        }
    }
    let [
        Some(tests),
        Some(passed),
        Some(failed),
        Some(cancelled),
        Some(skipped),
        Some(todo),
    ] = counts
    else {
        return false;
    };
    let total = [passed, failed, skipped, todo]
        .into_iter()
        .try_fold(0_u64, u64::checked_add);
    header
        && plan == Some(points)
        && points > 0
        && failed_point
        && tests >= points
        && failed > 0
        && cancelled == 0
        && total == Some(tests)
}

fn is_environment_error(exit_code: i32, log_path: &Path) -> bool {
    if exit_code == 126 || exit_code == 127 {
        return true;
    }
    has_environment_error_diagnostic(log_path)
}

const ENVIRONMENT_ERROR_PATTERNS: &[&str] = &[
    ": command not found",
    "command not found",
    "not found on path",
    "executable file not found",
    "permission denied",
    "cannot execute",
];

fn has_environment_error_diagnostic(log_path: &Path) -> bool {
    log_contains_any(log_path, ENVIRONMENT_ERROR_PATTERNS)
}

fn contains_environment_error(lowercase: &str) -> bool {
    ENVIRONMENT_ERROR_PATTERNS
        .iter()
        .any(|pattern| lowercase.contains(pattern))
}

fn log_contains_any(log_path: &Path, patterns: &[&str]) -> bool {
    let Ok(log) = std::fs::read(log_path) else {
        return false;
    };
    let lower = String::from_utf8_lossy(&log).to_ascii_lowercase();
    patterns.iter().any(|pattern| lower.contains(pattern))
}

/// Whether the gate failed before it could run anything.
///
/// A broken build and a failing assertion are both the diff's fault, but they
/// are different repairs: one fixes a symbol, the other fixes behaviour.
/// Filing both as `TestFailure` hid that -- a stale test import of a renamed
/// symbol was recorded as a test failure, and the only tell was in the
/// numbers: exit 101 after 24s, against the ~400s a run that reaches the tests
/// takes.
///
/// This stays behind the resource and environment checks on purpose. A build
/// that dies because the disk is full is a host problem, and classifying it
/// here would let the tree-hash cache condemn the very change that frees the
/// space.
///
/// Scoped to cargo, whose "could not compile" line is unambiguous and is
/// emitted only when compilation itself failed. Other gates have no portable
/// equivalent, so they keep their existing classification rather than guess.
fn is_build_failure(command: &str, log_path: &Path) -> bool {
    command_mentions_cargo(command) && log_contains_any(log_path, &["could not compile"])
}

fn command_mentions_cargo(command: &str) -> bool {
    command
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_' && ch != '-')
        .any(|part| part == "cargo")
}

/// Spawn one gate command (`sh -c`, own process group, output to log),
/// maintaining the pidfile for cancellation. Returns the exit code.
struct GateCommandContext<'a> {
    cwd: &'a Path,
    comparison_base: Option<&'a str>,
    /// Free bytes on `cwd`'s filesystem, measured once by the caller: the
    /// headroom check refuses on it and the gate result records it.
    available_bytes: Option<u64>,
    available_inodes: Option<u64>,
    /// Written into the log header so the log carries its own load context.
    environment: &'a GateEnvironment,
    log_path: &'a Path,
    run_dir: &'a Path,
    session_id: Option<i64>,
    gate_name: &'a str,
    content_gate_v1: bool,
    tree: &'a str,
    worker_id: &'a str,
    owner_paths: &'a [String],
    /// Sanitized PATH shared by profile probes and the gate subprocess.
    subprocess_path: Option<&'a std::ffi::OsStr>,
    configured_timeout_seconds: Option<u64>,
    timeout_seconds: Option<u64>,
    absolute_deadline: Option<Instant>,
    started: Instant,
    progress: &'a dyn GateProgressSink,
    resources: Option<&'a GateResourceRuntime>,
    managed_cache: Option<&'a ManagedGateCacheRuntime>,
    /// Filled once the command's disposable broker database is prepared, so
    /// the caller can report it whatever the command then does.
    broker_database: &'a std::cell::OnceCell<crate::GateBrokerDatabase>,
    /// Set immediately after spawn, including paths returning an I/O error.
    /// Zero means no command started. Tests not exercising finalization can
    /// omit the slot; the production caller always supplies it.
    command_process_group: Option<&'a std::sync::atomic::AtomicI32>,
    /// The labels the command puts on what it starts (#287).
    run_labels: &'a crate::gate_debris::GateRunLabels,
}

struct GateCommandOutcome {
    exit_code: Option<i32>,
    timed_out: bool,
    resource_error: Option<String>,
    capture_error: Option<String>,
    first_output_ms: Option<i64>,
    output_bytes: u64,
}

fn format_gate_timeout_diagnostic(
    configured_timeout_seconds: Option<u64>,
    effective_timeout_seconds: u64,
    environment: &GateEnvironment,
    load_at_timeout: Option<crate::gate_admission::LoadSample>,
) -> String {
    let load_at_start = environment
        .load_avg_1m_start
        .zip(environment.cpu_count)
        .filter(|(_, cpus)| *cpus > 0)
        .map(|(load_1m, cpus)| crate::gate_admission::LoadSample { load_1m, cpus });
    let start = load_at_start
        .map(crate::gate_admission::describe_load)
        .unwrap_or_else(|| "unavailable".into());
    let at_timeout = load_at_timeout
        .map(crate::gate_admission::describe_load)
        .unwrap_or_else(|| "unavailable".into());
    let scaled_from = configured_timeout_seconds
        .filter(|configured| *configured < effective_timeout_seconds)
        .map(|configured| format!(" (configured {configured}s, scaled from start load)"))
        .unwrap_or_default();

    format!(
        "aethyme gate timeout exceeded after {effective_timeout_seconds}s{scaled_from}; host load at start: {start}; host load at timeout: {at_timeout}\n"
    )
}

/// The private directory holding one gate command's broker database.
///
/// The name carries the owning process id, not only tempfile's random suffix.
/// That suffix comes from fastrand, whose unix seed hashes nothing but the
/// monotonic clock and the thread id -- no OS entropy -- so two gate workers
/// that seed in the same clock tick draw identical names. While both
/// directories exist tempfile retries past the clash, but gates on the same
/// owner paths run one after the other: the second worker then recreates the
/// first worker's just-deleted path, and a child that escaped the first gate
/// (#361) would write into the second gate's database while both logs name
/// the same file (#430). Concurrent workers are distinct live processes, so
/// their ids cannot collide however their generators were seeded.
fn isolated_broker_db_dir(run_dir: &Path, owner_pid: u32) -> std::io::Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .prefix(&format!("broker-db-{owner_pid}-"))
        .tempdir_in(run_dir)
}

fn require_command_allowance(deadline: Option<Instant>) -> Result<(), std::io::Error> {
    if deadline.is_some_and(|cutoff| Instant::now() >= cutoff) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "native gate allowance exhausted before command dispatch",
        ));
    }
    Ok(())
}

fn command_completion_is_late(deadline: Option<Instant>) -> bool {
    deadline.is_some_and(|cutoff| Instant::now() >= cutoff)
}

fn wait_gate_child(
    child: &mut std::process::Child,
    context: &GateCommandContext<'_>,
    process_group: i32,
    collector: &std::sync::Arc<std::sync::Mutex<bounded_log::BoundedGateLog>>,
    drain_failed: &std::sync::atomic::AtomicBool,
    resource_stop_requested: &std::sync::atomic::AtomicBool,
) -> (Result<std::process::ExitStatus, std::io::Error>, bool) {
    wait_gate_child_with_signaler(
        child,
        context,
        process_group,
        collector,
        drain_failed,
        resource_stop_requested,
        signal_owned_process_group,
    )
}

fn wait_gate_child_with_signaler(
    child: &mut std::process::Child,
    context: &GateCommandContext<'_>,
    process_group: i32,
    collector: &std::sync::Arc<std::sync::Mutex<bounded_log::BoundedGateLog>>,
    drain_failed: &std::sync::atomic::AtomicBool,
    resource_stop_requested: &std::sync::atomic::AtomicBool,
    mut signal_group: impl FnMut(i32, i32) -> std::io::Result<()>,
) -> (Result<std::process::ExitStatus, std::io::Error>, bool) {
    let deadline = context.timeout_seconds.map(Duration::from_secs);
    let mut timed_out = false;
    let status = 'wait: loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                timed_out = command_completion_is_late(context.absolute_deadline);
                break Ok(status);
            }
            Ok(None)
                if drain_failed.load(std::sync::atomic::Ordering::Acquire)
                    || resource_stop_requested.load(std::sync::atomic::Ordering::Acquire)
                    || context.progress.early_verification_cancelled() == Some(true) =>
            {
                let renewal_failed =
                    resource_stop_requested.load(std::sync::atomic::Ordering::Acquire);
                if renewal_failed {
                    collector
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .write_note(
                            b"aethyme: host resource lease renewal failed; stopping the gate while its leader is still owned\n",
                        );
                }
                // Only this waiter handles interruption. The
                // branch is reached after `try_wait()` returned `None`, so
                // the leader is still unreaped and the process-group id has
                // not been released for reuse.
                signal_group_and_note(&mut signal_group, process_group, libc::SIGTERM, collector);
                let grace_deadline = Instant::now() + Duration::from_secs(1);
                let final_status = loop {
                    match child.try_wait() {
                        Ok(Some(status)) => break Ok(status),
                        Ok(None) if Instant::now() >= grace_deadline => {
                            signal_group_and_note(
                                &mut signal_group,
                                process_group,
                                libc::SIGKILL,
                                collector,
                            );
                            break child.wait();
                        }
                        Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                        Err(error) => break Err(error),
                    }
                };
                break 'wait final_status;
            }
            Ok(None)
                if deadline.is_some_and(|deadline| context.started.elapsed() >= deadline)
                    || context
                        .absolute_deadline
                        .is_some_and(|cutoff| Instant::now() >= cutoff) =>
            {
                timed_out = true;
                let seconds = context.timeout_seconds.unwrap_or_default();
                let load_at_timeout = load_average_1m()
                    .zip(logical_cpu_count())
                    .filter(|(load_1m, cpus)| load_1m.is_finite() && *load_1m >= 0.0 && *cpus > 0)
                    .map(|(load_1m, cpus)| crate::gate_admission::LoadSample { load_1m, cpus });
                let diagnostic = format_gate_timeout_diagnostic(
                    context.configured_timeout_seconds,
                    seconds,
                    context.environment,
                    load_at_timeout,
                );
                collector
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .write_note(diagnostic.as_bytes());
                signal_group_and_note(&mut signal_group, process_group, libc::SIGTERM, collector);
                let grace_deadline = Instant::now() + Duration::from_secs(1);
                let final_status = loop {
                    match child.try_wait() {
                        Ok(Some(status)) => break Ok(status),
                        Ok(None) if Instant::now() >= grace_deadline => {
                            signal_group_and_note(
                                &mut signal_group,
                                process_group,
                                libc::SIGKILL,
                                collector,
                            );
                            break child.wait();
                        }
                        Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                        Err(error) => break Err(error),
                    }
                };
                break 'wait final_status;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(error) => break Err(error),
        }
    };
    (status, timed_out)
}

pub(crate) fn signal_owned_process_group(process_group: i32, signal: i32) -> std::io::Result<()> {
    // SAFETY: callers invoke this only while the owned leader is unreaped
    // (running, or exited and observed with `WNOWAIT` but not yet waited
    // for): its process, or its zombie, keeps the process-group ID reserved,
    // so the signal cannot reach a group that reused the ID.
    let result = unsafe { libc::killpg(process_group, signal) };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn signal_group_and_note(
    signal_group: &mut impl FnMut(i32, i32) -> std::io::Result<()>,
    process_group: i32,
    signal: i32,
    collector: &std::sync::Arc<std::sync::Mutex<bounded_log::BoundedGateLog>>,
) {
    if let Err(error) = signal_group(process_group, signal) {
        let message = format!("aethyme: could not signal owned gate process group: {error}\n");
        collector
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .write_note(message.as_bytes());
    }
}

/// This is an absence probe, never a signal to a possibly recycled group.
/// Deliberately escaping the command's process group is outside the cooperative
/// gate contract. A positive observation or any other error remains unknown.
pub(crate) fn gate_process_group_absent(process_group: i32) -> bool {
    if process_group == 0 {
        return true;
    }
    if process_group < 0 {
        return false;
    }
    let deadline = Instant::now() + Duration::from_millis(200);
    process_group_absent_by(deadline, || {
        // SAFETY: signal zero only probes the integer process-group identifier.
        // It does not stop any process, including a group that reused the id.
        if unsafe { libc::killpg(process_group, 0) } == 0 {
            None
        } else {
            std::io::Error::last_os_error().raw_os_error()
        }
    })
}

/// Poll `probe` (a signal-zero probe of a process group: `None` when the
/// group exists, otherwise the errno) until `deadline`. Only `ESRCH` proves
/// the group gone. `EPERM` and `EINTR` prove nothing (on macOS a group whose
/// last member is exiting, or is a zombie, answers `EPERM`), so polling goes
/// on; any other error, or the deadline, leaves it unproven.
fn process_group_absent_by(deadline: Instant, mut probe: impl FnMut() -> Option<i32>) -> bool {
    loop {
        match probe() {
            Some(libc::ESRCH) => return true,
            None | Some(libc::EPERM | libc::EINTR) => {}
            Some(_) => return false,
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod process_group_absence_tests {
    use super::process_group_absent_by;
    use std::time::{Duration, Instant};

    /// `EPERM` from the probe (a group whose last member is exiting) is not
    /// proof of absence and not a reason to give up: polling goes on until
    /// `ESRCH` or the deadline.
    #[test]
    fn eperm_keeps_polling_and_never_proves_absence() {
        let mut answers = vec![
            Some(libc::ESRCH),
            Some(libc::EPERM),
            Some(libc::EPERM),
            None,
        ];
        assert!(process_group_absent_by(
            Instant::now() + Duration::from_secs(5),
            || answers.pop().unwrap()
        ));
        assert!(!process_group_absent_by(
            Instant::now() + Duration::from_millis(50),
            || Some(libc::EPERM)
        ));
        assert!(!process_group_absent_by(
            Instant::now() + Duration::from_secs(5),
            || Some(libc::EINVAL)
        ));
    }
}

fn request_resource_stop(
    stop_requested: &std::sync::atomic::AtomicBool,
    error_slot: &std::sync::Mutex<Option<String>>,
    message: String,
) {
    {
        let mut slot = error_slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.is_none() {
            *slot = Some(bounded_gate_diagnostic(message));
        }
    }
    stop_requested.store(true, std::sync::atomic::Ordering::Release);
}

fn bounded_gate_diagnostic(mut message: String) -> String {
    const MAX_DIAGNOSTIC_BYTES: usize = 4 * 1024;
    if message.len() > MAX_DIAGNOSTIC_BYTES {
        let mut boundary = MAX_DIAGNOSTIC_BYTES;
        while !message.is_char_boundary(boundary) {
            boundary -= 1;
        }
        message.truncate(boundary);
        message.push_str("…[truncated]");
    }
    message
}

fn spawn_gate_command(
    command: &mut std::process::Command,
    deadline: Option<Instant>,
) -> Result<std::process::Child, std::io::Error> {
    require_command_allowance(deadline)?;
    command.spawn()
}

fn remove_gate_pidfile_after_setup_failure(pidfile: &Path, reason: &str) {
    match std::fs::remove_file(pidfile) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => crate::warn_unrecorded(reason, Err::<(), _>(error)),
    }
}

fn run_gate_command(
    command: &str,
    context: GateCommandContext<'_>,
    artifact_use: &mut GateArtifactUseGuard,
) -> Result<GateCommandOutcome, std::io::Error> {
    // Unattended bulk deleters on this volume yield the disk while it runs.
    let _foreground_io = crate::foreground_io::ForegroundIoMark::enter("gate", context.cwd);
    run_gate_command_inner(command, &context, artifact_use)
}

fn run_gate_command_inner(
    command: &str,
    context: &GateCommandContext<'_>,
    artifact_use: &mut GateArtifactUseGuard,
) -> Result<GateCommandOutcome, std::io::Error> {
    use std::os::unix::process::CommandExt;

    let setup = crate::phase_telemetry::span("gate_command_setup");
    if context.progress.early_verification_cancelled() == Some(true) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Interrupted,
            "early verification candidate was superseded",
        ));
    }
    require_command_allowance(context.absolute_deadline)?;

    // Before anything is spawned. A build that runs out of space reports link
    // failures and unrelated test failures rather than a disk error, and that
    // verdict is then cached against the tree -- so the retry that would clear
    // it is exactly what the cache prevents. Refusing here keeps the condition
    // and its symptom attached to each other.
    let available_bytes = context.available_bytes;
    let available_inodes = context.available_inodes;
    if crate::disk_headroom::refusal_with_headroom(
        available_bytes,
        available_inodes,
        crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES,
        crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
    )
    .is_some()
    {
        // Sized only once refusing: the walk costs seconds on a warm cache,
        // which a gate about to fail can afford and one about to run cannot.
        let measured = context.managed_cache.and_then(|cache| {
            let root = cache.directory.parent()?;
            Some((
                root,
                directory_usage(root).ok()?,
                cache.provenance.key.as_str(),
                // A missing active key directory holds nothing; the rest of
                // the cache is still worth naming.
                directory_usage(&cache.directory).unwrap_or_default(),
            ))
        });
        let refusal = crate::disk_headroom::refusal_with_headroom_and_gate_cache(
            available_bytes,
            available_inodes,
            crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES,
            crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
            measured.map(
                |(root, total_usage, active_key, active_usage)| crate::GateCacheUsage {
                    root,
                    total_bytes: total_usage.bytes,
                    total_inodes: total_usage.inodes,
                    active_key,
                    active_bytes: active_usage.bytes,
                    active_inodes: active_usage.inodes,
                },
            ),
        )
        .unwrap_or_default();
        return Err(std::io::Error::new(
            std::io::ErrorKind::StorageFull,
            format!("gate {refusal}"),
        ));
    }

    let collector = std::sync::Arc::new(std::sync::Mutex::new(
        bounded_log::BoundedGateLog::create(context.log_path)?,
    ));
    // Before the command's own output, so the head of every gate log says
    // which toolchain produced the verdict below it. A gate that ran against
    // a wrapper is otherwise indistinguishable after the fact from one that
    // ran against the real thing (#177).
    //
    // Keep the log file in the broker. The child writes only to pipes, and
    // bounded drainers append the output without giving it an unbounded file
    // descriptor.
    {
        let mut log = collector
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        log.write_header(crate::git::subprocess_path_note().as_bytes())?;
        crate::warn_unrecorded(
            "write the gate environment line to the gate log",
            log.write_header(gate_environment_note(context.environment).as_bytes()),
        );
    }
    // Gates execute binaries built from the tree under test.  Those binaries
    // may contain a broker-storage migration that is not present on any
    // reviewed branch yet.  Never let such a child discover the operator's
    // repository database through the normal worktree resolution (#232).
    // Keep the database in a unique temporary directory so the isolation is
    // both per gate and automatically reclaimed when the child exits.
    let isolated_broker_db = isolated_broker_db_dir(context.run_dir, std::process::id())?;
    let isolated_broker_db_path = isolated_broker_db.path().canonicalize()?.join("broker.db");
    let isolated_broker_scope = crate::gate_database::for_child(
        context.cwd,
        &isolated_broker_db_path,
        std::env::var_os(crate::gate_database::SCOPE_ENV).as_deref(),
    )?;
    // Recorded before the command runs, as one JSON line, so the log of any
    // verdict names the only database its children could have written (#361).
    let target = crate::GateBrokerDatabase::from_scope(&isolated_broker_scope)?;
    {
        let (database, truncated) = bounded_log::bounded_json(&target)?;
        let prefix = crate::git::SUBPROCESS_PATH_NOTE_PREFIX.as_bytes();
        let remaining = collector
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .header_remaining();
        let fits = prefix
            .len()
            .saturating_add(b"broker database ".len())
            .saturating_add(database.len())
            .saturating_add(1)
            <= remaining;
        let mut note = Vec::with_capacity(64 + database.len());
        note.extend_from_slice(prefix);
        if truncated || !fits {
            note.extend_from_slice(b"broker database metadata omitted (over 64 KiB)\n");
        } else {
            note.extend_from_slice(b"broker database ");
            note.extend_from_slice(&database);
            note.push(b'\n');
        }
        collector
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .write_header(&note)?;
    }
    let host_schemas = protected_schema_versions(&target);
    context.broker_database.set(target).map_err(|_| {
        std::io::Error::other("gate broker database was prepared twice for one command")
    })?;
    let mut process = std::process::Command::new("sh");
    process
        .arg("-c")
        .arg(command)
        .current_dir(context.cwd)
        .env_remove("AETHYME_CONTENT_GATE_MODE")
        .env("AETHYME_GATE_WORKER_ID", context.worker_id)
        .env("AETHYME_TEST_DB_SUFFIX", context.worker_id)
        .env_remove(crate::session_scratch::SESSION_SCRATCH_ENV)
        .env(crate::BROKER_DB_ENV, &isolated_broker_db_path)
        .env(crate::gate_database::SCOPE_ENV, isolated_broker_scope)
        .env_remove("AETHYME_GATE_BASE_COMMIT")
        .env("AETHYME_GATE_OWNER_PATHS", context.owner_paths.join(":"))
        .env(crate::gate_debris::GATE_RUN_ID_ENV, &context.run_labels.run)
        .env(
            crate::gate_debris::GATE_LABELS_ENV,
            context.run_labels.env_value(),
        )
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .process_group(0);
    if let Some(base) = context.comparison_base {
        process.env("AETHYME_GATE_BASE_COMMIT", base);
    }
    if let Some(resources) = context.resources {
        for (key, value) in resources.grant.environment() {
            process.env(key, value);
        }
    }
    process.env_remove("AETHYME_CONTENT_GATE_MODE");
    if context.content_gate_v1 {
        process.env("AETHYME_CONTENT_GATE_MODE", "v1-uncached");
    }
    if let Some(cache) = context.managed_cache {
        process.env("AETHYME_GATE_CACHE_DIR", &cache.directory);
    }
    // The session's scratch directory, when this process resolved one for
    // it; an inherited value naming another session's is removed above.
    if let Some(scratch) = context
        .session_id
        .and_then(crate::session_scratch::remembered_for_commands)
    {
        process.env(crate::session_scratch::SESSION_SCRATCH_ENV, scratch);
    }
    // A temp directory of its own inside it, so what the command leaves
    // under `$TMPDIR` goes with the run rather than staying in the system
    // temp folder. Dropped when this function returns, after the command
    // and its process group were reaped, whatever the outcome.
    // Below the gate headroom (this gate's own reading) it keeps the
    // inherited temp folder, so temp writes add nothing to a full volume.
    let command_temp = context
        .session_id
        .filter(|session_id| crate::command_temp::remembered_enabled(*session_id))
        .and_then(crate::session_scratch::remembered_for_commands)
        .filter(|_| {
            let pressured = crate::command_temp::pressured_counts(
                context.available_bytes,
                context.available_inodes,
            );
            if pressured {
                crate::phase_telemetry::add(
                    "command_temp_skipped_pressure",
                    std::time::Duration::ZERO,
                );
            }
            !pressured
        })
        .and_then(|scratch| crate::command_temp::CommandTemp::create(&scratch));
    if let Some(temp) = &command_temp {
        temp.apply(&mut process);
    }
    // One host-wide Node.js compile cache (`crate::node_compile_cache`).
    if let Some((key, value)) = context
        .session_id
        .and_then(crate::node_compile_cache::environment_for_session)
    {
        process.env(key, value);
    }
    // From the same reading the log header records, so a log always shows
    // the capacity the command sized itself on.
    match crate::gate_admission::idle_cpus(
        context.environment.load_avg_1m_start,
        context.environment.cpu_count,
    ) {
        Some(idle) => process.env(crate::gate_admission::IDLE_CPUS_ENV, idle.to_string()),
        None => process.env_remove(crate::gate_admission::IDLE_CPUS_ENV),
    };
    // A gate resolves `git` and `cargo` through PATH, not through the binary
    // this crate proved for itself, so a wrapper the broker routed around
    // still reaches the gate. Left alone when the probe proved nothing to
    // remove.
    if let Some(path) = context.subprocess_path {
        process.env("PATH", path);
    }
    if context.progress.early_verification_cancelled() == Some(true) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Interrupted,
            "early verification candidate was superseded",
        ));
    }
    artifact_use.dispatch_attempted();
    drop(setup);
    let child_execution = crate::phase_telemetry::subprocess_span(&process);
    let mut child = match spawn_gate_command(&mut process, context.absolute_deadline) {
        Ok(child) => child,
        Err(error) => {
            // A failed spawn call confirms that this invocation has no child.
            artifact_use.confirm_no_spawn_or_quiescence();
            return Err(error);
        }
    };
    if let Some(slot) = context.command_process_group {
        slot.store(child.id() as i32, std::sync::atomic::Ordering::Release);
    }
    let process_group = child.id() as i32;
    let marker_start = match artifact_use.producer_mut() {
        Some(producer) => producer.mark_process_started(&child, process_group),
        None => Ok(()),
    };
    if let Err(error) = marker_start {
        // The leader is still our unreaped child, so this assigned group id
        // cannot have been recycled. Keep the marker if either the child or
        // original group cannot be confirmed settled.
        // SAFETY: killpg receives the assigned process-group id and a signal.
        unsafe {
            libc::killpg(process_group, libc::SIGKILL);
        }
        let wait_error = child.wait().err();
        let settlement = if gate_process_group_absent(process_group) {
            let producer = artifact_use.producer_mut().expect("producer was present");
            // A failed identity capture leaves no process identity: the child
            // was killed and reaped above and its group is absent, which is
            // the proof `finish_reaped_without_identity` requires.
            if producer.has_process_identity() {
                producer.finish_verified_quiescence(&mut child).err()
            } else {
                producer.finish_reaped_without_identity(&mut child).err()
            }
        } else {
            Some(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "gate process group remained present after marker failure",
            ))
        };
        let details = [
            Some(format!(
                "could not persist gate artifact-use process identity: {error}"
            )),
            wait_error.map(|error| format!("could not reap gate after marker failure: {error}")),
            settlement.map(|error| format!("artifact-use settlement failed: {error}")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("; ");
        return Err(std::io::Error::other(details));
    }

    let pidfile = context
        .session_id
        .filter(|_| context.progress.early_verification_cancelled().is_none())
        .map(|sid| {
            context
                .run_dir
                .join(format!("{sid}-{}.pid", context.gate_name))
        });
    if let Some(pidfile) = &pidfile {
        let pid = child.id() as i32;
        let record = GatePidRecord {
            pgid: pid,
            tree: context.tree.to_string(),
            pid: Some(pid),
            start: process_start_time(pid),
            run: Some(context.run_labels.run.clone()),
            // Unresolvable: record no checkout, so readers treat the run as
            // "owner unknown" rather than as a gate somewhere else.
            checkout: std::fs::canonicalize(context.cwd).ok(),
        };
        if let Err(error) = write_gate_pidfile(pidfile, &record) {
            // Without a pidfile the run cannot be cancelled from outside, so
            // it must not run untracked. The child is unreaped, so its PID
            // and group cannot have been reused.
            // SAFETY: killpg takes plain integers and has no memory-safety
            // preconditions.
            unsafe {
                libc::killpg(pid, libc::SIGKILL);
            }
            let _ = child.wait();
            return Err(error);
        }
    }
    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            // SAFETY: the child is unreaped, so its process group cannot have
            // been reused.
            unsafe {
                libc::killpg(child.id() as i32, libc::SIGKILL);
            }
            crate::warn_unrecorded(
                "reap gate child after stdout pipe setup failure",
                child.wait(),
            );
            if let Some(pidfile) = &pidfile {
                remove_gate_pidfile_after_setup_failure(
                    pidfile,
                    "remove the gate pidfile after stdout pipe setup failure",
                );
            }
            return Err(std::io::Error::other("gate stdout pipe was not created"));
        }
    };
    let stderr = match child.stderr.take() {
        Some(stderr) => stderr,
        None => {
            // SAFETY: the child is unreaped, so its process group cannot have
            // been reused.
            unsafe {
                libc::killpg(child.id() as i32, libc::SIGKILL);
            }
            crate::warn_unrecorded(
                "reap gate child after stderr pipe setup failure",
                child.wait(),
            );
            if let Some(pidfile) = &pidfile {
                remove_gate_pidfile_after_setup_failure(
                    pidfile,
                    "remove the gate pidfile after stderr pipe setup failure",
                );
            }
            return Err(std::io::Error::other("gate stderr pipe was not created"));
        }
    };
    if let Err(error) =
        bounded_log::set_nonblocking(&stdout).and_then(|()| bounded_log::set_nonblocking(&stderr))
    {
        // The child is unreaped and its process group cannot be reused.
        // SAFETY: killpg takes plain integers and has no memory-safety
        // preconditions.
        unsafe {
            libc::killpg(child.id() as i32, libc::SIGKILL);
        }
        crate::warn_unrecorded(
            "reap gate child after nonblocking pipe setup failure",
            child.wait(),
        );
        if let Some(pidfile) = &pidfile {
            remove_gate_pidfile_after_setup_failure(
                pidfile,
                "remove the gate pidfile after nonblocking pipe setup failure",
            );
        }
        return Err(error);
    }
    let stop_drainers = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let drain_failed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let drain_error = std::sync::Arc::new(std::sync::Mutex::new(None));
    let first_output = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(-1));
    let fatal_resource_error = std::sync::Arc::new(std::sync::Mutex::new(None));
    let resource_stop_requested = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let command_started = context.started;
    let progress = context.progress;
    let gate_name = context.gate_name;
    let (status, timed_out, pipes_incomplete, stdout_result, stderr_result) =
        std::thread::scope(|scope| {
            let stdout_reader = scope.spawn({
                let collector = collector.clone();
                let stop = stop_drainers.clone();
                let first_output = first_output.clone();
                let drain_failed = drain_failed.clone();
                let drain_error = drain_error.clone();
                move || {
                    bounded_log::drain_pipe(
                        stdout,
                        collector,
                        stop,
                        first_output,
                        drain_failed,
                        drain_error,
                        command_started,
                    )
                }
            });
            let stderr_reader = scope.spawn({
                let collector = collector.clone();
                let stop = stop_drainers.clone();
                let first_output = first_output.clone();
                let drain_failed = drain_failed.clone();
                let drain_error = drain_error.clone();
                move || {
                    bounded_log::drain_pipe(
                        stderr,
                        collector,
                        stop,
                        first_output,
                        drain_failed,
                        drain_error,
                        command_started,
                    )
                }
            });
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            let progress_interval = heartbeat_interval();
            let renewal = context.resources.map(|runtime| {
                (
                    runtime.resource_db_path.clone(),
                    runtime.grant.clone(),
                    runtime.ttl_seconds,
                )
            });
            let interval = renewal
                .as_ref()
                .map(|(_, _, ttl)| Duration::from_secs((ttl / 3).max(1)))
                .map(|renewal| renewal.min(progress_interval))
                .unwrap_or(progress_interval);
            let thread_error = fatal_resource_error.clone();
            let thread_stop_requested = resource_stop_requested.clone();
            let renewal_thread = scope.spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut renewal = renewal;
                    let mut last_progress = Instant::now();
                    loop {
                        match done_rx.recv_timeout(interval) {
                            Ok(()) => break,
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                                request_resource_stop(
                                    &thread_stop_requested,
                                    &thread_error,
                                    "gate resource-renewal shutdown control disconnected".into(),
                                );
                                break;
                            }
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                                if let Some((resource_db_path, grant, ttl_seconds)) =
                                    renewal.as_mut()
                                {
                                    match crate::HostResourceCoordinator::open(resource_db_path)
                                        .and_then(|mut coordinator| {
                                            coordinator.renew(
                                                &grant.lease.lease_id,
                                                grant.lease.generation,
                                                &grant.ownership_token,
                                                *ttl_seconds,
                                            )
                                        }) {
                                        Ok(lease) => grant.lease = lease,
                                        Err(error) => {
                                            // Keep retrying while the last confirmed TTL still
                                            // grants authority. Ask the sole child waiter to stop
                                            // the process before that authority expires.
                                            if epoch_ms().saturating_add(1_000)
                                                >= grant.lease.expires_at
                                            {
                                                request_resource_stop(
                                                    &thread_stop_requested,
                                                    &thread_error,
                                                    error.to_string(),
                                                );
                                                break;
                                            }
                                        }
                                    }
                                }
                                if last_progress.elapsed() >= progress_interval {
                                    progress.report(&format!(
                                        "gate {} running... {}s",
                                        gate_name,
                                        command_started.elapsed().as_secs()
                                    ));
                                    last_progress = Instant::now();
                                }
                            }
                        }
                    }
                }));
                if result.is_err() {
                    request_resource_stop(
                        &thread_stop_requested,
                        &thread_error,
                        "gate resource-renewal thread panicked".into(),
                    );
                }
            });
            let process_group = child.id() as i32;
            let (status, timed_out) = wait_gate_child(
                &mut child,
                context,
                process_group,
                &collector,
                &drain_failed,
                &resource_stop_requested,
            );
            if done_tx.send(()).is_err() {
                request_resource_stop(
                    &resource_stop_requested,
                    &fatal_resource_error,
                    "gate resource-renewal thread stopped before its shutdown signal".into(),
                );
            }
            if renewal_thread.join().is_err() {
                request_resource_stop(
                    &resource_stop_requested,
                    &fatal_resource_error,
                    "gate resource-renewal thread could not be joined".into(),
                );
            }
            let drain_deadline = Instant::now() + bounded_log::PIPE_DRAIN_GRACE;
            while !(stdout_reader.is_finished() && stderr_reader.is_finished())
                && Instant::now() < drain_deadline
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            let pipes_incomplete = !(stdout_reader.is_finished() && stderr_reader.is_finished());
            if pipes_incomplete {
                stop_drainers.store(true, std::sync::atomic::Ordering::Release);
            }
            let stdout_result = stdout_reader
                .join()
                .unwrap_or_else(|_| Err(std::io::Error::other("stdout reader panicked")));
            let stderr_result = stderr_reader
                .join()
                .unwrap_or_else(|_| Err(std::io::Error::other("stderr reader panicked")));
            (
                status,
                timed_out,
                pipes_incomplete,
                stdout_result,
                stderr_result,
            )
        });
    drop(child_execution);
    if let Some(pidfile) = &pidfile {
        let _ = std::fs::remove_file(pidfile);
    }
    let marker_settlement = match artifact_use.producer_mut() {
        Some(producer) if producer.is_unsettled_running() => {
            Some(producer.finish_verified_quiescence(&mut child))
        }
        _ => None,
    };
    let artifact_use_error = match marker_settlement {
        Some(Ok(())) => {
            artifact_use.confirm_no_spawn_or_quiescence();
            None
        }
        Some(Err(error)) => Some(format!(
            "gate artifact-use settlement could not be confirmed: {error}"
        )),
        None => None,
    };
    let capture_error = if pipes_incomplete {
        Some(format!(
            "gate output capture incomplete: stdout/stderr pipes stayed open after {}s; remaining output was discarded",
            bounded_log::PIPE_DRAIN_GRACE.as_secs()
        ))
    } else if let Err(error) = stdout_result {
        Some(format!("gate stdout capture failed: {error}"))
    } else if let Err(error) = stderr_result {
        Some(format!("gate stderr capture failed: {error}"))
    } else {
        drain_error
            .lock()
            .ok()
            .and_then(|message| message.clone())
            .map(|error| format!("gate output capture failed: {error}"))
    };
    let summary = collector
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .finish();
    let mut capture_error = capture_error;
    if capture_error.is_none() && summary.incomplete {
        capture_error = Some("gate output log could not be stored completely".to_string());
    }
    if let Some(error) = capture_error.as_deref() {
        collector
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .append_note_after_finish(format!("aethyme: {error}\n").as_bytes());
    }
    let resource_error = fatal_resource_error
        .lock()
        .ok()
        .and_then(|mut error| error.take())
        .or_else(|| {
            collector
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .write_error()
                .map(|error| format!("gate log capture failed: {error}"))
        });
    let resource_error = match (resource_error, artifact_use_error) {
        (Some(resource), Some(artifact)) => Some(format!("{resource}; {artifact}")),
        (Some(resource), None) => Some(resource),
        (None, artifact) => artifact,
    };
    // Killed-by-signal surfaces as no exit code; absent a resource error,
    // `None` remains a non-conclusive cancellation.
    let observed_first_output = first_output.load(std::sync::atomic::Ordering::Acquire);
    // Isolation is environment-based, and a child can clear its environment.
    // Whatever it did, a verdict produced while a protected database changed
    // schema is not one to cache: the run is invalidated, never passed.
    if let Some(broker_database) = context.broker_database.get() {
        let after = protected_schema_versions(broker_database);
        if after != host_schemas {
            return Err(std::io::Error::other(HostBrokerDatabaseChanged {
                before: host_schemas,
                after,
            }));
        }
    }
    Ok(GateCommandOutcome {
        exit_code: status?.code(),
        timed_out,
        resource_error,
        capture_error,
        first_output_ms: match observed_first_output {
            -1 if summary.output_bytes > 0 => Some(context.started.elapsed().as_millis() as i64),
            -1 => None,
            elapsed => Some(elapsed),
        },
        output_bytes: summary.output_bytes,
    })
}

/// One-minute load average, or `None` when the platform will not report it.
/// A missing reading is recorded as unknown; it never fails the gate.
pub(crate) fn load_average_1m() -> Option<f64> {
    let mut loads = [0f64; 1];
    // SAFETY: `loads` is a valid, writable buffer of exactly the one element
    // requested, and `getloadavg` writes at most that many samples.
    let read = unsafe { libc::getloadavg(loads.as_mut_ptr(), 1) };
    (read >= 1 && loads[0].is_finite() && loads[0] >= 0.0).then_some(loads[0])
}

/// Logical CPUs online, so a load average can be normalised.
pub(crate) fn logical_cpu_count() -> Option<i64> {
    // SAFETY: `sysconf` takes a plain integer name and has no memory-safety
    // preconditions.
    let count = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
    (count > 0).then_some(count as i64)
}

fn cpu_suffix(environment: &GateEnvironment) -> String {
    environment
        .cpu_count
        .map(|cpus| format!("/{cpus} cpus"))
        .unwrap_or_default()
}

/// The gate log's machine-environment header line. It shares the
/// [`crate::git::SUBPROCESS_PATH_NOTE_PREFIX`] so every reader that holds
/// aethyme's own header out of a gate's output holds this line out too.
fn gate_environment_note(environment: &GateEnvironment) -> String {
    let load = environment
        .load_avg_1m_start
        .map(|load| format!("load 1m {load:.1}{}", cpu_suffix(environment)))
        .unwrap_or_else(|| "load 1m unknown".to_string());
    let disk = environment
        .free_disk_bytes_start
        .and_then(|bytes| u64::try_from(bytes).ok())
        .map(|bytes| format!("{} free", crate::disk_headroom::format_gibibytes(bytes)))
        .unwrap_or_else(|| "free disk unknown".to_string());
    format!(
        "{}{load}, {disk}\n",
        crate::git::SUBPROCESS_PATH_NOTE_PREFIX
    )
}

fn append_gate_log(path: &Path, message: &str) -> Result<(), std::io::Error> {
    append_gate_diagnostic(path, message, false)
}

/// Record why a gate could not start, creating the log if it does not exist.
///
/// [`append_gate_log`] opens for append only, which is correct while a gate is
/// running: the log was created before the spawn, so a missing file there
/// means something else is wrong and should not be papered over. It is wrong
/// for a start failure. `run_gate_command` refuses on disk headroom *before*
/// `File::create`, so the log does not exist yet -- and an append-only write
/// returns `NotFound`, which is how the one message explaining the empty log
/// got discarded twice over (#167, #168).
/// Schema version of each protected repository's shared broker database;
/// `None` where it is absent or unreadable.
fn protected_schema_versions(target: &crate::GateBrokerDatabase) -> Vec<(PathBuf, Option<i64>)> {
    target
        .protected_repositories
        .iter()
        .map(|root| {
            let database = root.join(crate::BROKER_DB_RELPATH);
            let version = database
                .is_file()
                .then(|| {
                    rusqlite::Connection::open_with_flags(
                        &database,
                        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
                    )
                    .ok()
                    .and_then(|conn| crate::schema::current_version(&conn).ok())
                })
                .flatten();
            (database, version)
        })
        .collect()
}

/// A protected shared broker database changed schema while a gate ran.
#[derive(Debug)]
struct HostBrokerDatabaseChanged {
    before: Vec<(PathBuf, Option<i64>)>,
    after: Vec<(PathBuf, Option<i64>)>,
}

impl std::fmt::Display for HostBrokerDatabaseChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let version = |v: &Option<i64>| v.map_or("absent".to_string(), |v| v.to_string());
        for ((database, before), (_, after)) in self.before.iter().zip(&self.after) {
            if before != after {
                write!(
                    f,
                    "shared broker database {} changed schema from {} to {} while the gate ran; \
                     the verdict is discarded (#361)",
                    database.display(),
                    version(before),
                    version(after)
                )?;
            }
        }
        Ok(())
    }
}

impl std::error::Error for HostBrokerDatabaseChanged {}

fn write_gate_diagnostic(path: &Path, message: &str) -> Result<(), std::io::Error> {
    append_gate_diagnostic(path, message, true)
}

fn append_gate_diagnostic(path: &Path, message: &str, create: bool) -> Result<(), std::io::Error> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.append(true).write(true).create(create);
    let mut file = options.open(path)?;
    let remaining = bounded_log::MAX_LOG_BYTES.saturating_sub(file.metadata()?.len());
    let keep = usize::try_from(remaining)
        .unwrap_or(usize::MAX)
        .min(message.len());
    file.write_all(&message.as_bytes()[..keep])
}

/// Give a failing gate log a name no later run can reuse.
///
/// Gate logs are named after `(gate, tree, worker)`, which is stable across
/// re-runs of the same tree -- exactly the case where both logs matter. A fail
/// followed by a pass on an unchanged tree is the signature of a flake, and
/// letting the pass overwrite the fail leaves no evidence it ever happened.
/// Passing runs keep the generic name so the directory stays bounded.
///
/// A rename that cannot happen is not worth failing a gate over, so the
/// original path is returned and the result still points at a real file.
fn preserve_failed_gate_log(log_path: &Path, status: GateStatus) -> PathBuf {
    if status == GateStatus::Pass {
        return log_path.to_path_buf();
    }
    let Some(stem) = log_path.file_stem().and_then(|stem| stem.to_str()) else {
        return log_path.to_path_buf();
    };
    let preserved = log_path.with_file_name(format!("{stem}.fail-{}.log", epoch_ms()));
    match std::fs::rename(log_path, &preserved) {
        Ok(()) => preserved,
        Err(_) => log_path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn content_gate_kind_disables_tree_cache_and_rejects_unsafe_configuration() {
        let base = "[[gate]]\nname='editorial'\nkind='content-gate-v1'\nmanifest='gate.json'\ntimeout_seconds=30\n";
        let gates = parse_gates(base).unwrap();
        assert!(gates[0].content_gate_v1);
        assert!(!gates[0].cache);
        assert_eq!(gates[0].command, "aethyme content-gate run 'gate.json'");
        for suffix in [
            "cache=true\n",
            "command='true'\n",
            "triggers=['docs/**']\n",
            "[gate.managed_cache]\nkey='x'\nmax_bytes=1\n",
        ] {
            assert!(parse_gates(&format!("{base}{suffix}")).is_err(), "{suffix}");
        }
        assert!(
            parse_gates("[[gate]]\nname='x'\nkind='content-gate-v1'\nmanifest='gate.json'\n")
                .is_err()
        );
    }

    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    #[cfg(unix)]
    #[test]
    fn content_gate_executes_again_on_the_same_tree() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let mut store = BrokerStore::open(&root.path().join("broker.db")).unwrap();
        let mut gate = parse_gates("[[gate]]\nname='editorial'\nkind='content-gate-v1'\nmanifest='x.json'\ntimeout_seconds=30\n").unwrap().remove(0);
        // The launcher is substituted here solely to test broker cache routing.
        gate.command = "true".into();
        for _ in 0..2 {
            let outcomes = run_all_in(
                &mut store,
                &checkout_root,
                &checkout,
                std::slice::from_ref(&gate),
                None,
                CachePolicy::Use,
                GateStorageLocations::default(),
            )
            .unwrap();
            assert_eq!(outcomes.len(), 1);
            assert_eq!(outcomes[0].status, GateStatus::Pass);
            assert!(!outcomes[0].cached);
        }
    }

    #[cfg(unix)]
    #[test]
    fn content_gate_with_surviving_child_fails_closed() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let mut store = BrokerStore::open(&root.path().join("broker.db")).unwrap();
        let mut gate = parse_gates("[[gate]]\nname='editorial'\nkind='content-gate-v1'\nmanifest='x.json'\ntimeout_seconds=30\n").unwrap().remove(0);
        // Substitute only the launcher: reproduce a validator descendant that
        // closes its pipes but remains in the broker-supervised process group.
        gate.command = "(/bin/sleep 2) </dev/null >/dev/null 2>&1 & exit 0".into();
        let outcomes = run_all_in(
            &mut store,
            &checkout_root,
            &checkout,
            std::slice::from_ref(&gate),
            None,
            CachePolicy::Bypass,
            GateStorageLocations::default(),
        )
        .unwrap();
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Error);
        let log = std::fs::read_to_string(outcomes[0].log_path.as_ref().unwrap()).unwrap();
        assert!(
            log.contains("gate writer cleanup could not be confirmed"),
            "{log}"
        );
    }

    #[test]
    fn incomplete_checkout_refuses_gate_before_execution_or_cache_lookup() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        git_in(
            &checkout_root,
            &["update-index", "--skip-worktree", "file.txt"],
        );
        std::fs::remove_file(checkout_root.join("file.txt")).unwrap();
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let mut store = BrokerStore::open(&root.path().join("broker.db")).unwrap();
        let gate = synthetic_gate("sentinel", true, "touch should-not-run");
        for policy in [CachePolicy::Use, CachePolicy::Bypass] {
            let error = run_all_in(
                &mut store,
                &checkout_root,
                &checkout,
                std::slice::from_ref(&gate),
                None,
                policy,
                GateStorageLocations::default(),
            )
            .unwrap_err();
            assert!(error.to_string().contains("file.txt"), "{error}");
            assert!(!checkout_root.join("should-not-run").exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn gate_artifact_admission_waits_for_a_transient_lifecycle_claim() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let store = BrokerStore::open(&root.path().join("broker.db")).unwrap();
        let claim = crate::file_lock::acquire_repository_lifecycle_lock(&checkout_root).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(150));
                drop(claim);
            });
            let guard = begin_gate_artifact_use(&store, &checkout_root, &checkout, None, None)
                .expect("gate admission should wait for the short claim");
            drop(guard);
        });
    }

    #[cfg(unix)]
    #[test]
    fn gate_artifact_admission_respects_an_expired_deadline() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let store = BrokerStore::open(&root.path().join("broker.db")).unwrap();
        let claim = crate::file_lock::acquire_repository_lifecycle_lock(&checkout_root).unwrap();
        let error = match begin_gate_artifact_use(
            &store,
            &checkout_root,
            &checkout,
            None,
            Some(Instant::now()),
        ) {
            Ok(_) => panic!("expired deadline must not admit a gate"),
            Err(error) => error,
        };
        assert!(
            error
                .to_string()
                .contains("gate admission deadline exhausted"),
            "{error}"
        );
        drop(claim);
    }

    #[cfg(unix)]
    #[test]
    fn gate_artifact_admission_does_not_wait_past_a_live_deadline() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let store = BrokerStore::open(&root.path().join("broker.db")).unwrap();
        let claim = crate::file_lock::acquire_repository_lifecycle_lock(&checkout_root).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(500));
                drop(claim);
            });
            let deadline = Instant::now() + Duration::from_millis(100);
            assert!(
                begin_gate_artifact_use(&store, &checkout_root, &checkout, None, Some(deadline))
                    .is_err(),
                "a later lock release must not turn an expired admission into success"
            );
        });
    }

    #[test]
    fn managed_cache_shortfall_refuses_admission_on_its_own_volume() {
        let probes = vec![
            GateStorageProbe {
                label: "repository state and gate output",
                path: PathBuf::from("/repo/.aethyme"),
            },
            GateStorageProbe {
                label: "gate checkout",
                path: PathBuf::from("/t7/checkout"),
            },
            GateStorageProbe {
                label: "managed gate cache",
                path: PathBuf::from("/cache/gates/key"),
            },
        ];
        let mut read = Vec::new();
        let refusal = gate_storage_refusal_with(
            &probes,
            |_| None,
            |path| {
                if path.starts_with("/repo") {
                    Some(1)
                } else if path.starts_with("/t7") {
                    Some(2)
                } else {
                    Some(3)
                }
            },
            |path| {
                read.push(path.to_path_buf());
                Some(crate::disk_headroom::DiskHeadroom {
                    bytes: if path.starts_with("/cache") {
                        1024 * 1024 * 1024
                    } else {
                        10 * 1024 * 1024 * 1024
                    },
                    inodes: Some(200_000),
                })
            },
        );

        let refusal = refusal.expect("the managed cache is below the gate floor");
        assert!(refusal.contains("managed gate cache storage at /cache/gates/key"));
        assert_eq!(
            read,
            probes
                .iter()
                .map(|probe| probe.path.clone())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn storage_refusal_records_a_nonverdict_without_creating_gate_output() {
        let root = tempfile::tempdir().unwrap();
        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let gate = Gate {
            name: "cargo".into(),
            command: "cargo test".into(),
            content_gate_v1: false,
            explicit_only: false,
            cost: 1,
            triggers: Vec::new(),
            cache: false,
            timeout_seconds: None,
            resources: Vec::new(),
            resource_ttl_seconds: 60,
            resource_wait_seconds: 0,
            max_load_per_cpu: None,
            managed_cache: None,
            definition_hash: "definition".into(),
            matcher: None,
        };
        let progress = Lines::default();

        let outcome = gate_storage_resource_failure(
            &mut store,
            &gate,
            "tree",
            None,
            "managed cache is below the gate reserve",
            None,
            &progress,
        )
        .unwrap();

        assert_eq!(outcome.status, GateStatus::Error);
        assert_eq!(
            outcome.failure_class,
            Some(GateFailureClass::ResourceContention)
        );
        assert!(outcome.is_host_fault());
        assert_eq!(outcome.output_bytes, None);
        assert_eq!(outcome.log_path, None);
        assert!(!root.path().join(".aethyme/logs/gates").exists());
        assert!(progress.0.lock().unwrap()[0].contains("managed cache"));
    }

    #[test]
    fn storage_refusal_is_not_persisted_when_broker_database_admission_fails() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let gate = synthetic_gate("cargo", false, "touch should-not-run");
        let before_events = store.events_after(0, 100).unwrap();
        let before_rows: i64 = rusqlite::Connection::open(&database)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM gate_results WHERE gate_name = 'cargo'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let progress = Lines::default();
        let admission_host = SequencedAdmissionHost::new(vec![None]);
        let artifact_marker_seen = std::cell::Cell::new(false);

        let outcomes = run_selections_with_admission(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &admission_host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| Some("broker database is below the gate reserve".to_string()),
            |_, _, _, _| {
                artifact_marker_seen.set(matches!(
                    crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                        &checkout_root,
                        &checkout_root,
                    ),
                    Ok(
                        crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                            crate::file_lock::artifact_use::ArtifactUseReclaimBlock::Contended
                        )
                    )
                ));
                Some("gate checkout is below the gate reserve".to_string())
            },
        )
        .unwrap();

        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Error);
        assert!(
            artifact_marker_seen.get(),
            "marker must precede storage admission"
        );
        assert_eq!(
            outcomes[0].failure_class,
            Some(GateFailureClass::ResourceContention)
        );
        let after_rows: i64 = rusqlite::Connection::open(&database)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM gate_results WHERE gate_name = 'cargo'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(after_rows, before_rows);
        assert_eq!(
            store.events_after(0, 100).unwrap().len(),
            before_events.len()
        );
        assert!(progress.0.lock().unwrap().iter().any(|line| {
            line.contains("storage refusal is unrecorded")
                && line.contains("broker database is below the gate reserve")
        }));
        assert!(!checkout_root.join(".aethyme/logs/gates").exists());
        assert!(!checkout_root.join("should-not-run").exists());
    }

    #[test]
    fn overlapping_gate_request_reuses_the_durable_producer_verdict() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let gate = synthetic_gate("shared", true, "false");
        let tree = checkout.working_tree_hash().unwrap();
        let profile = crate::gate_profile::ExecutionProfile::fixture_complete();
        let shard = gate_verdict_shard(&gate, &tree, profile.digest().unwrap());
        let producer_claim = crate::file_lock::ExclusiveFileLock::try_acquire(
            crate::file_lock::open_gate_verdict_lock(&checkout_root, shard).unwrap(),
        )
        .unwrap()
        .unwrap();

        struct EarlyWorker;
        impl GateProgressSink for EarlyWorker {
            fn report(&self, line: &str) {
                panic!("early verification must not wait: {line}");
            }

            fn early_verification_cancelled(&self) -> Option<bool> {
                Some(false)
            }
        }
        let (early_claim, early_waited) =
            claim_gate_verdict(&checkout_root, shard, None, &EarlyWorker).unwrap();
        assert!(early_claim.is_none());
        assert!(!early_waited);

        struct OnWait<F>(std::sync::Mutex<Option<F>>);
        impl<F: FnOnce() + Send> GateProgressSink for OnWait<F> {
            fn report(&self, line: &str) {
                if line == "Waiting for an in-flight gate verdict" {
                    self.0.lock().unwrap().take().unwrap()();
                }
            }
        }
        let producer_run = std::sync::atomic::AtomicI64::new(0);
        let run = &producer_run;
        let provenance = profile.provenance();
        let result = NewGateResult {
            gate_name: gate.name.clone(),
            tree_hash: tree,
            definition_hash: gate.definition_hash.clone(),
            status: GateStatus::Pass,
            failure_class: None,
            exit_code: Some(0),
            duration_ms: Some(10),
            wait_duration_ms: Some(0),
            first_output_ms: None,
            output_bytes: Some(0),
            log_path: None,
            session_id: None,
        };
        let progress = OnWait(std::sync::Mutex::new(Some(move || {
            let mut writer = BrokerStore::open(&database).unwrap();
            let id = writer
                .record_gate_result_with_execution_profile(
                    &result,
                    &crate::GateEnvironment::default(),
                    Some(&provenance),
                )
                .unwrap();
            run.store(id, std::sync::atomic::Ordering::Relaxed);
            drop(producer_claim);
        })));
        let outcomes = run_selections_with_profile_capture(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &SequencedAdmissionHost::new(vec![None]),
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| None,
            |_, _, _, _| None,
            |_, _| profile.clone(),
        )
        .unwrap();

        let producer_run = producer_run.load(std::sync::atomic::Ordering::Relaxed);
        assert!(producer_run > 0);
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].cached);
        assert_eq!(outcomes[0].run_id, Some(producer_run));
        assert_eq!(outcomes[0].status, GateStatus::Pass);
        assert!(outcomes[0].wait_duration_ms.unwrap() > 0);
        assert!(!checkout_root.join(".aethyme/logs/gates").exists());
    }

    #[test]
    fn cached_verdict_survives_a_refused_telemetry_write() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let gate = synthetic_gate("cached", true, "false");
        let tree = checkout.working_tree_hash().unwrap();
        let execution_profile = crate::gate_profile::ExecutionProfile::fixture_complete();
        let cache_provenance = execution_profile.provenance();
        assert_eq!(
            cache_provenance.execution_profile_digest.as_deref(),
            execution_profile.digest(),
            "the synthetic cached row must use the captured profile"
        );
        assert!(
            execution_profile.digest().is_some(),
            "the telemetry fixture must supply a complete profile"
        );
        store
            .record_gate_result_with_execution_profile(
                &NewGateResult {
                    gate_name: gate.name.clone(),
                    tree_hash: tree,
                    definition_hash: gate.definition_hash.clone(),
                    status: GateStatus::Pass,
                    failure_class: None,
                    exit_code: Some(0),
                    duration_ms: Some(1),
                    wait_duration_ms: Some(0),
                    first_output_ms: None,
                    output_bytes: Some(0),
                    log_path: None,
                    session_id: None,
                },
                &crate::GateEnvironment::default(),
                Some(&cache_provenance),
            )
            .unwrap();
        let before = store.events_after(0, 100).unwrap();
        let progress = Lines::default();
        let admission_host = SequencedAdmissionHost::new(vec![None]);

        let profile_captures = std::cell::Cell::new(0);
        let profile_marker_seen = std::cell::Cell::new(false);
        let outcomes = run_selections_with_profile_capture(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &admission_host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| Some("broker database is below the gate reserve".to_string()),
            |_, _, _, _| panic!("a cache hit cannot dispatch a gate"),
            |_, _| {
                profile_captures.set(profile_captures.get() + 1);
                profile_marker_seen.set(matches!(
                    crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                        &checkout_root,
                        &checkout_root,
                    ),
                    Ok(
                        crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                            crate::file_lock::artifact_use::ArtifactUseReclaimBlock::Contended
                        )
                    )
                ));
                execution_profile.clone()
            },
        )
        .unwrap();

        assert_eq!(profile_captures.get(), 1);
        assert!(
            profile_marker_seen.get(),
            "profile probes need a visible marker"
        );
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].cached);
        assert_eq!(outcomes[0].status, GateStatus::Pass);
        assert_eq!(store.events_after(0, 100).unwrap().len(), before.len());
        assert!(progress.0.lock().unwrap().iter().any(|line| {
            line.contains("cache hit event unrecorded") && line.contains("below the gate reserve")
        }));
        assert!(!checkout_root.join(".aethyme/logs/gates").exists());
    }

    #[cfg(unix)]
    #[test]
    fn uncertain_profile_probe_retains_marker_and_refuses_gate_dispatch() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let gate = synthetic_gate("uncertain-profile", true, "touch profile-child-started");
        let progress = Lines::default();
        let admission_host = SequencedAdmissionHost::new(vec![None]);

        let result = run_selections_with_profile_capture(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &admission_host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| None,
            |_, _, _, _| panic!("uncertain profile must not reach gate admission"),
            |_, _| crate::gate_profile::ExecutionProfile::fixture_uncertain(),
        );

        assert!(result.is_err());
        assert!(!checkout_root.join("profile-child-started").exists());
        assert!(matches!(
            crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                &checkout_root,
                &checkout_root,
            )
            .unwrap(),
            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                crate::file_lock::artifact_use::ArtifactUseReclaimBlock::UnknownProducer { .. }
            )
        ));
    }

    #[cfg(unix)]
    #[test]
    fn quiescent_incomplete_profile_runs_uncached_and_settles_marker() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let gate = synthetic_gate("quiescent-profile", true, "touch profile-child-started");
        let progress = Lines::default();
        let admission_host = SequencedAdmissionHost::new(vec![None]);

        let outcomes = run_selections_with_profile_capture(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &admission_host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| None,
            |_, _, _, _| None,
            |_, _| crate::gate_profile::ExecutionProfile::fixture_incomplete_quiescent(),
        )
        .unwrap();

        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Pass);
        assert!(!outcomes[0].cached);
        assert!(checkout_root.join("profile-child-started").exists());
        assert!(matches!(
            crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                &checkout_root,
                &checkout_root,
            )
            .unwrap(),
            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(_)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn unwinding_after_dispatch_attempt_retains_predispatch_marker() {
        let root = tempfile::tempdir().unwrap();
        init_repo(root.path());
        let producer = match crate::file_lock::artifact_use::begin_artifact_use(
            root.path(),
            root.path(),
            0,
            "gate-test:0:dispatch-unwind",
        )
        .unwrap()
        {
            crate::file_lock::artifact_use::ArtifactUseAdmission::Admitted(producer) => *producer,
            crate::file_lock::artifact_use::ArtifactUseAdmission::ProtocolUnavailable => {
                panic!("Unix test filesystem should support directory sync")
            }
        };
        let guard = GateArtifactUseGuard::with_producer(producer);
        let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut guard = guard;
            guard.dispatch_attempted();
            panic!("simulated interruption after the dispatch boundary");
        }));

        assert!(unwind.is_err());
        assert!(matches!(
            crate::file_lock::artifact_use::try_artifact_use_reclaimer(root.path(), root.path())
                .unwrap(),
            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                crate::file_lock::artifact_use::ArtifactUseReclaimBlock::UnknownProducer { .. }
            )
        ));
    }

    #[test]
    fn low_storage_admission_still_cancels_an_obsolete_gate_run() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let session = store
            .register_session(&crate::types::NewSession {
                worktree_path: checkout_root.display().to_string(),
                branch: "agent/test-low-storage-cancellation".to_string(),
                origin: crate::types::SessionOrigin::Adopted,
                task: None,
                diff_base: None,
                adoption_base: None,
                adopted_head: None,
                repository_contract: None,
                pid: None,
                command: None,
                log_path: None,
                agent_identity: None,
            })
            .unwrap();
        let session_id = session.id;
        let gate = synthetic_gate("slow", false, "touch should-not-run");
        let pidfile = running_dir(&checkout_root).join(format!("{session_id}-slow.pid"));
        std::fs::create_dir_all(pidfile.parent().unwrap()).unwrap();
        std::fs::write(
            &pidfile,
            GatePidRecord {
                pgid: 1,
                tree: "obsolete-tree".to_string(),
                pid: Some(1),
                start: None,
                run: None,
                checkout: None,
            }
            .render(),
        )
        .unwrap();
        let progress = Lines::default();
        let admission_host = SequencedAdmissionHost::new(vec![None]);
        let pidfile_at_admission = pidfile.clone();

        let outcomes = run_selections_with_admission(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            Some(session_id),
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &admission_host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| None,
            move |_, _, _, _| {
                assert!(
                    !pidfile_at_admission.exists(),
                    "obsolete gate cancellation must precede dispatch admission"
                );
                Some("checkout is below the gate reserve".to_string())
            },
        )
        .unwrap();

        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Error);
        assert_eq!(
            outcomes[0].failure_class,
            Some(GateFailureClass::ResourceContention)
        );
        assert!(!pidfile.exists());
        assert!(!checkout_root.join(".aethyme/logs/gates").exists());
        assert!(!checkout_root.join("should-not-run").exists());
        let cancelled: i64 = rusqlite::Connection::open(&database)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM gate_results
                 WHERE gate_name = 'slow' AND tree_hash = 'obsolete-tree'
                   AND session_id = ?1
                   AND status = 'cancelled'",
                [session_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(cancelled, 1);
    }

    fn synthetic_gate(name: &str, cache: bool, command: &str) -> Gate {
        Gate {
            name: name.to_string(),
            command: command.to_string(),
            content_gate_v1: false,
            explicit_only: false,
            cost: 1,
            triggers: Vec::new(),
            cache,
            timeout_seconds: None,
            resources: Vec::new(),
            resource_ttl_seconds: 60,
            resource_wait_seconds: 0,
            max_load_per_cpu: None,
            managed_cache: None,
            definition_hash: format!("{name}-definition"),
            matcher: None,
        }
    }

    #[cfg(unix)]
    fn run_test_gate_entrypoint(
        checkout_root: PathBuf,
        database: PathBuf,
        command: String,
    ) -> std::thread::JoinHandle<Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError>> {
        std::thread::spawn(move || {
            let mut store = BrokerStore::open(&database).unwrap();
            let checkout = GitRepo::discover(&checkout_root).unwrap();
            let mut gate = synthetic_gate("artifact-admission", false, &command);
            gate.timeout_seconds = Some(10);
            let progress = Lines::default();
            let admission_host = SequencedAdmissionHost::new(vec![None]);
            run_selections_with_admission(
                &mut store,
                &checkout_root,
                &checkout,
                vec![Selection {
                    gate: &gate,
                    triggered_by: None,
                    owner_paths: Vec::new(),
                }],
                None,
                CachePolicy::Bypass,
                GateRuntimeContext {
                    fresh_checkout: false,
                    slot_handoff: None,
                    progress: &progress,
                    admission_host: &admission_host,
                    deadline: None,
                    comparison_base: None,
                    storage: GateStorageLocations::default(),
                },
                |_, _| None,
                |_, _, _, _| None,
            )
        })
    }

    #[cfg(unix)]
    #[test]
    fn real_gate_selection_refuses_busy_admission_and_holds_it_until_settlement() {
        use std::time::{Duration, Instant};

        let owner = tempfile::tempdir().unwrap();
        let checkout_root = owner.path().join("checkout");
        init_repo(&checkout_root);
        let database = owner.path().join("broker.db");
        let reservation = match crate::file_lock::artifact_use::try_artifact_use_reclaimer(
            &checkout_root,
            &checkout_root,
        )
        .unwrap()
        {
            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(reservation) => {
                reservation
            }
            blocked => panic!("fresh checkout should admit the test reclaimer: {blocked:?}"),
        };

        let conflict_sentinel = checkout_root.join(".artifact-conflict-started");
        let refused = run_test_gate_entrypoint(
            checkout_root.clone(),
            database.clone(),
            "touch .artifact-conflict-started".into(),
        )
        .join()
        .unwrap();
        assert!(
            refused.is_err(),
            "busy artifact admission must abort before dispatch"
        );
        assert!(
            !conflict_sentinel.exists(),
            "the real gate entrypoint must not dispatch after artifact admission refusal"
        );
        drop(reservation);

        let ready = checkout_root.join(".artifact-ready");
        let release = checkout_root.join(".artifact-release");
        let running = run_test_gate_entrypoint(
            checkout_root.clone(),
            database,
            "touch .artifact-ready; while [ ! -e .artifact-release ]; do /bin/sleep 0.01; done"
                .into(),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let ready_seen = ready.exists();
        let producer_is_busy = matches!(
            crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                &checkout_root,
                &checkout_root
            ),
            Ok(
                crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                    crate::file_lock::artifact_use::ArtifactUseReclaimBlock::Contended
                )
            )
        );
        let release_result = std::fs::write(&release, b"continue");
        let completed = running.join().unwrap().unwrap();

        assert!(release_result.is_ok(), "could not release controlled gate");
        assert!(
            ready_seen,
            "controlled gate did not reach its running sentinel"
        );
        assert!(
            producer_is_busy,
            "the actual gate entrypoint was not admitted"
        );
        assert_eq!(completed.len(), 1);
        assert_eq!(completed[0].status, GateStatus::Pass);
        let _ = std::fs::remove_file(ready);
        let _ = std::fs::remove_file(release);
        assert!(matches!(
            crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                &checkout_root,
                &checkout_root
            )
            .unwrap(),
            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(_)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn working_tree_clean_filter_runs_under_artifact_use_marker() {
        let owner = tempfile::tempdir().unwrap();
        let checkout_root = owner.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        std::fs::write(
            checkout_root.join(".gitattributes"),
            "filter-input.txt filter=observe-marker\n",
        )
        .unwrap();
        std::fs::write(checkout_root.join("filter-input.txt"), b"initial\n").unwrap();
        let commit = std::process::Command::new("git")
            .args(["add", "--", ".gitattributes", "filter-input.txt"])
            .current_dir(&checkout_root)
            .status()
            .unwrap();
        assert!(commit.success());
        let commit = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=Gate test",
                "-c",
                "user.email=gate@example.invalid",
                "commit",
                "-m",
                "add filter fixture",
            ])
            .current_dir(&checkout_root)
            .status()
            .unwrap();
        assert!(commit.success());

        let filter_script = owner.path().join("observe-filter.sh");
        let filter_observed = owner.path().join("filter-observed");
        std::fs::write(
            &filter_script,
            "#!/bin/sh\nfor marker in .aethyme/run/artifact-use/*.markers/*.json; do\n  if [ -f \"$marker\" ]; then : > \"$1\"; break; fi\ndone\ncat\n",
        )
        .unwrap();
        let mut permissions = std::fs::metadata(&filter_script).unwrap().permissions();
        permissions.set_mode(0o700);
        std::fs::set_permissions(&filter_script, permissions).unwrap();
        let quote = |path: &Path| format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"));
        let clean_command = format!("sh {} {}", quote(&filter_script), quote(&filter_observed));
        let config = std::process::Command::new("git")
            .args(["config", "filter.observe-marker.clean", &clean_command])
            .current_dir(&checkout_root)
            .status()
            .unwrap();
        assert!(config.success());
        let config = std::process::Command::new("git")
            .args(["config", "filter.observe-marker.required", "true"])
            .current_dir(&checkout_root)
            .status()
            .unwrap();
        assert!(config.success());
        std::fs::write(checkout_root.join("filter-input.txt"), b"changed\n").unwrap();

        let database = owner.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let gate = synthetic_gate("filter-marker", false, "true");
        let progress = Lines::default();
        let admission_host = SequencedAdmissionHost::new(vec![None]);
        let outcomes = run_selections_with_admission(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &admission_host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| None,
            |_, _, _, _| None,
        )
        .unwrap();

        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Pass);
        assert!(
            filter_observed.exists(),
            "the working-tree clean filter must observe the marker before it can write"
        );
    }

    /// A gate whose child ran but whose process identity could not be
    /// captured: the gate kills and reaps it and clears the marker instead of
    /// leaving a `pre_dispatch` file no reconciler may remove.
    #[cfg(unix)]
    #[test]
    fn a_failed_identity_capture_clears_the_marker_after_the_child_is_reaped() {
        let owner = tempfile::tempdir().unwrap();
        let checkout_root = owner.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let database = owner.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let gate = synthetic_gate("capture-failure", false, "true");
        let progress = Lines::default();
        let admission_host = SequencedAdmissionHost::new(vec![None]);
        let recorder = crate::phase_telemetry::Recorder::default();
        crate::file_lock::artifact_use::FAIL_IDENTITY_CAPTURE.with(|flag| flag.set(true));
        let outcomes = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            run_selections_with_admission(
                &mut store,
                &checkout_root,
                &checkout,
                vec![Selection {
                    gate: &gate,
                    triggered_by: None,
                    owner_paths: Vec::new(),
                }],
                None,
                CachePolicy::Use,
                GateRuntimeContext {
                    fresh_checkout: false,
                    slot_handoff: None,
                    progress: &progress,
                    admission_host: &admission_host,
                    deadline: None,
                    comparison_base: None,
                    storage: GateStorageLocations::default(),
                },
                |_, _| None,
                |_, _, _, _| None,
            )
        };
        crate::file_lock::artifact_use::FAIL_IDENTITY_CAPTURE.with(|flag| flag.set(false));
        let outcomes = outcomes.unwrap();
        assert_eq!(outcomes.len(), 1);
        assert_ne!(
            outcomes[0].status,
            GateStatus::Pass,
            "a gate that could not be tracked does not pass"
        );
        let runtime = checkout_root.join(".aethyme/run/artifact-use");
        let markers = std::fs::read_dir(&runtime)
            .unwrap()
            .filter_map(|entry| {
                let path = entry.unwrap().path();
                path.to_string_lossy().ends_with(".markers").then_some(path)
            })
            .flat_map(|dir| std::fs::read_dir(dir).unwrap())
            .count();
        assert_eq!(markers, 0, "the marker was cleared");
        assert_eq!(
            recorder
                .totals()
                .1
                .get("artifact_use_marker_cleared_after_capture_failure")
                .copied(),
            Some(1)
        );
    }

    #[cfg(unix)]
    #[test]
    fn completed_nonzero_clean_filter_settles_marker_without_dispatch() {
        assert_clean_filter_failure_settles_marker(false);
    }

    #[cfg(unix)]
    #[test]
    fn stopped_timed_out_clean_filter_settles_marker_without_dispatch() {
        assert_clean_filter_failure_settles_marker(true);
    }

    #[cfg(unix)]
    fn assert_clean_filter_failure_settles_marker(timeout: bool) {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        std::fs::write(
            checkout_root.join(".gitattributes"),
            "filter-input.txt filter=fail-clean\n",
        )
        .unwrap();
        std::fs::write(checkout_root.join("filter-input.txt"), b"initial\n").unwrap();
        let add = std::process::Command::new("git")
            .args(["add", "--", ".gitattributes", "filter-input.txt"])
            .current_dir(&checkout_root)
            .status()
            .unwrap();
        assert!(add.success());
        let commit = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=Gate test",
                "-c",
                "user.email=gate@example.invalid",
                "commit",
                "-m",
                "add failing filter fixture",
            ])
            .current_dir(&checkout_root)
            .status()
            .unwrap();
        assert!(commit.success());
        let filter_command = if timeout {
            "printf started > .git/timeout-filter-started; sleep 30; cat"
        } else {
            "exit 1"
        };
        let config = std::process::Command::new("git")
            .args(["config", "filter.fail-clean.clean", filter_command])
            .current_dir(&checkout_root)
            .status()
            .unwrap();
        assert!(config.success());
        let config = std::process::Command::new("git")
            .args(["config", "filter.fail-clean.required", "true"])
            .current_dir(&checkout_root)
            .status()
            .unwrap();
        assert!(config.success());
        std::fs::write(checkout_root.join("filter-input.txt"), b"changed\n").unwrap();

        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let gate = synthetic_gate("failing-clean-filter", false, "touch should-not-run");
        let progress = Lines::default();
        let admission_host = SequencedAdmissionHost::new(vec![None]);
        let _git_deadline =
            timeout.then(|| crate::git::limit_git_until(Instant::now() + Duration::from_secs(3)));
        let result = run_selections_with_admission(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &admission_host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| None,
            |_, _, _, _| None,
        );

        assert!(result.is_err());
        if timeout {
            assert!(checkout_root.join(".git/timeout-filter-started").exists());
        }
        assert!(!checkout_root.join("should-not-run").exists());
        assert!(matches!(
            crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                &checkout_root,
                &checkout_root,
            )
            .unwrap(),
            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(_)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn closed_session_gate_refuses_before_dispatching_child() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        let session = store
            .register_session(&crate::types::NewSession {
                worktree_path: checkout_root.display().to_string(),
                branch: "agent/test-closed-gate-marker".to_string(),
                origin: crate::types::SessionOrigin::Spawned,
                task: None,
                diff_base: None,
                adoption_base: None,
                adopted_head: None,
                repository_contract: None,
                pid: None,
                command: None,
                log_path: None,
                agent_identity: None,
            })
            .unwrap();
        store
            .set_session_status(session.id, crate::SessionStatus::Closed, None)
            .unwrap();
        let gate = synthetic_gate("closed-session", false, "touch closed-child-started");
        let progress = Lines::default();
        let admission_host = SequencedAdmissionHost::new(vec![None]);

        let result = run_selections_with_admission(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            Some(session.id),
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &admission_host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| None,
            |_, _, _, _| None,
        );

        assert!(result.is_err());
        assert!(!checkout_root.join("closed-child-started").exists());
    }

    /// The command sees the idle capacity derived from the reading its log
    /// header records, and no value at all when the load was not measured --
    /// not one inherited from whatever started the broker.
    #[test]
    fn gate_command_receives_the_measured_idle_cpus_or_none() {
        let seen_by = |environment: &GateEnvironment| {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap().join("repo");
            init_repo(&root);
            let run_dir = temp.path().join("run");
            std::fs::create_dir(&run_dir).unwrap();
            let log = temp.path().join("log");
            let database = std::cell::OnceCell::new();
            let labels = crate::gate_debris::GateRunLabels::new("idle", None, "synthetic");
            let lines = Lines::default();
            let outcome = run_gate_command(
                "printf %s \"${AETHYME_GATE_IDLE_CPUS-unset}\" > seen",
                command_context(
                    &root,
                    &run_dir,
                    &log,
                    environment,
                    &lines,
                    &database,
                    &labels,
                ),
                &mut GateArtifactUseGuard::without_marker(),
            )
            .unwrap();
            assert_eq!(outcome.exit_code, Some(0));
            std::fs::read_to_string(root.join("seen")).unwrap()
        };
        let measured = GateEnvironment {
            load_avg_1m_start: Some(3.4),
            cpu_count: Some(10),
            ..GateEnvironment::default()
        };
        assert_eq!(seen_by(&measured), "6");
        assert_eq!(seen_by(&GateEnvironment::default()), "unset");
    }

    #[test]
    fn bounded_command_refuses_expired_dispatch_and_late_success() {
        let root = tempfile::tempdir().unwrap();
        let deadline = Some(Instant::now() - Duration::from_secs(1));
        let environment = GateEnvironment::default();
        let database = std::cell::OnceCell::new();
        let labels = crate::gate_debris::GateRunLabels::new("deadline", None, "synthetic");
        let lines = Lines::default();
        let log = root.path().join("log");
        let context = || GateCommandContext {
            cwd: root.path(),
            comparison_base: None,
            available_bytes: None,
            available_inodes: None,
            environment: &environment,
            log_path: &log,
            run_dir: root.path(),
            session_id: None,
            gate_name: "deadline",
            content_gate_v1: false,
            tree: "synthetic",
            worker_id: "deadline",
            owner_paths: &[],
            subprocess_path: None,
            configured_timeout_seconds: Some(1),
            timeout_seconds: Some(1),
            absolute_deadline: deadline,
            started: Instant::now(),
            progress: &lines,
            resources: None,
            managed_cache: None,
            broker_database: &database,
            command_process_group: None,
            run_labels: &labels,
        };
        let result = run_gate_command(
            "touch dispatched",
            context(),
            &mut GateArtifactUseGuard::without_marker(),
        );
        assert_eq!(result.err().unwrap().kind(), std::io::ErrorKind::TimedOut);
        assert!(!root.path().join("dispatched").exists());
        let mut child = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        assert!(child.wait().unwrap().success());
        let group = i32::try_from(child.id()).unwrap();
        let collector = std::sync::Arc::new(std::sync::Mutex::new(
            bounded_log::BoundedGateLog::create(&log).unwrap(),
        ));
        let drain_failed = std::sync::atomic::AtomicBool::new(false);
        let resource_stop_requested = std::sync::atomic::AtomicBool::new(false);
        let renewal_error = std::sync::Mutex::new(None);
        request_resource_stop(
            &resource_stop_requested,
            &renewal_error,
            "injected late renewal failure".to_string(),
        );
        let mut signals = Vec::new();
        let (result, late) = wait_gate_child_with_signaler(
            &mut child,
            &context(),
            group,
            &collector,
            &drain_failed,
            &resource_stop_requested,
            |process_group, signal| {
                signals.push((process_group, signal));
                Ok(())
            },
        );
        assert!(result.unwrap().success());
        assert!(
            signals.is_empty(),
            "a reaped child group must never be signalled"
        );
        assert!(
            late,
            "production completion observer must reject late success"
        );
        assert!(
            !command_completion_is_late(None),
            "ordinary legacy completion keeps its existing semantics"
        );
    }

    #[cfg(unix)]
    #[test]
    fn renewal_failure_is_signalled_by_the_waiter_while_child_is_unreaped() {
        use std::os::unix::process::CommandExt;

        let root = tempfile::tempdir().unwrap();
        let log = root.path().join("log");
        let environment = GateEnvironment::default();
        let progress = Lines::default();
        let database = std::cell::OnceCell::new();
        let labels = crate::gate_debris::GateRunLabels::new("renewal-stop", None, "synthetic");
        let context = GateCommandContext {
            cwd: root.path(),
            comparison_base: None,
            available_bytes: None,
            available_inodes: None,
            environment: &environment,
            log_path: &log,
            run_dir: root.path(),
            session_id: None,
            gate_name: "renewal-stop",
            content_gate_v1: false,
            tree: "synthetic",
            worker_id: "renewal-stop",
            owner_paths: &[],
            subprocess_path: None,
            configured_timeout_seconds: Some(2),
            timeout_seconds: Some(2),
            absolute_deadline: None,
            started: Instant::now(),
            progress: &progress,
            resources: None,
            managed_cache: None,
            broker_database: &database,
            command_process_group: None,
            run_labels: &labels,
        };
        let collector = std::sync::Arc::new(std::sync::Mutex::new(
            bounded_log::BoundedGateLog::create(&log).unwrap(),
        ));
        let drain_failed = std::sync::atomic::AtomicBool::new(false);
        let resource_stop_requested =
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let renewal_error = std::sync::Arc::new(std::sync::Mutex::new(None));
        let mut command = std::process::Command::new("/bin/sleep");
        command.arg("30").process_group(0);
        let mut child = command.spawn().unwrap();
        let process_group = i32::try_from(child.id()).unwrap();

        let renewer_stop = resource_stop_requested.clone();
        let renewer_error = renewal_error.clone();
        let renewer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            request_resource_stop(
                &renewer_stop,
                &renewer_error,
                "injected resource renewal failure".to_string(),
            );
        });
        let mut signals = Vec::new();
        let (result, timed_out) = wait_gate_child_with_signaler(
            &mut child,
            &context,
            process_group,
            &collector,
            &drain_failed,
            &resource_stop_requested,
            |owned_group, signal| {
                assert_eq!(owned_group, process_group);
                signals.push(signal);
                signal_owned_process_group(owned_group, signal)
            },
        );
        renewer.join().unwrap();

        let status = result.unwrap();
        assert!(!status.success(), "renewal failure must stop the live gate");
        assert!(!timed_out);
        assert_eq!(signals, [libc::SIGTERM]);
        assert_eq!(
            renewal_error.lock().unwrap().as_deref(),
            Some("injected resource renewal failure")
        );
    }

    fn managed_gate_writer_lifecycle(command: &str, expected_quarantine: bool) {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repo");
        init_repo(&root);
        let checkout = GitRepo::discover(&root).unwrap();
        let mut store = BrokerStore::open(&owner.path().join("broker.db")).unwrap();
        let resource_db = owner.path().join("host-state/resources.db");
        let mut gate = synthetic_gate("writer-lifecycle", false, command);
        gate.managed_cache = Some(ManagedGateCache {
            key: "writer-cache".into(),
            max_bytes: 1024 * 1024,
        });
        let progress = Lines::default();
        let host = SequencedAdmissionHost::new(vec![None]);
        let outcomes = run_selections_with_admission(
            &mut store,
            &root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Bypass,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::Captured {
                    host_resource_db_path: Some(resource_db.clone()),
                    host_cache_dir: Some(owner.path().join("cache")),
                },
            },
            |_, _| None,
            |_, _, _, _| None,
        )
        .unwrap();
        assert_eq!(outcomes.len(), 1);
        let outcome = &outcomes[0];
        let mut coordinator = crate::HostResourceCoordinator::open(&resource_db).unwrap();
        let request = crate::HostResourceRequest {
            schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
            request_id: "independent-cache-writer".into(),
            repository: git_origin_fingerprint(&checkout),
            worktree_fingerprint: "independent".into(),
            run_id: "independent".into(),
            ttl_seconds: 60,
            holder_pid: Some(std::process::id()),
            resources: vec![crate::HostResourceRequirement {
                key: "managed_cache".into(),
                resource: crate::HostResourceKind::ExclusiveKey {
                    name: managed_cache_lease_name(
                        &git_origin_fingerprint(&checkout),
                        "writer-cache",
                    ),
                },
            }],
        };
        if expected_quarantine {
            assert_eq!(outcome.status, GateStatus::Error);
            assert!(
                coordinator.acquire(&request).is_err(),
                "a second writer acquired a possibly live cache"
            );
            let cache = outcome.managed_cache.as_ref().unwrap();
            assert_eq!(
                cache.bytes_after, None,
                "live-writer bytes cannot be a settled measurement"
            );
            let log = std::fs::read_to_string(outcome.log_path.as_ref().unwrap()).unwrap();
            assert!(
                log.contains("gate writer cleanup could not be confirmed"),
                "quarantine reason was omitted from the gate log:\n{log}"
            );
            assert!(
                log.contains("gate artifact-use settlement could not be confirmed"),
                "artifact settlement reason was omitted from the gate log:\n{log}"
            );
            let states: Vec<String> = rusqlite::Connection::open(&resource_db)
                .unwrap()
                .prepare("SELECT state FROM resource_leases ORDER BY generation")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            assert_eq!(states, ["quarantined"]);
        } else {
            assert_eq!(outcome.status, GateStatus::Pass);
            let next = coordinator.acquire(&request).unwrap();
            coordinator
                .release(
                    &next.lease.lease_id,
                    next.lease.generation,
                    &next.ownership_token,
                )
                .unwrap();
        }
    }

    #[test]
    fn closed_pipe_descendant_quarantines_cache_before_another_writer_can_acquire() {
        // Finite even if the production guard is deliberately removed. Closing
        // both streams makes output EOF insufficient as a liveness proof.
        managed_gate_writer_lifecycle(
            "(/bin/sleep 5; printf late >> \"$AETHYME_GATE_CACHE_DIR/late\") </dev/null >/dev/null 2>&1 & exit 0",
            true,
        );
    }

    #[test]
    fn quiescent_gate_releases_cache_for_another_writer() {
        managed_gate_writer_lifecycle("printf completed", false);
    }

    #[test]
    fn gate_group_probe_preserves_live_owned_children_and_rejects_invalid_ids() {
        use std::os::unix::process::CommandExt;
        assert!(gate_process_group_absent(0));
        assert!(!gate_process_group_absent(-1));
        let mut child = std::process::Command::new("/bin/cat")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let process_group = i32::try_from(child.id()).unwrap();
        let absent = gate_process_group_absent(process_group);
        let record = GatePidRecord {
            pgid: process_group,
            tree: "synthetic".into(),
            pid: Some(i32::MAX),
            start: Some(1),
            run: None,
            checkout: None,
        };
        let checked_active = checked_gate_record_active(&record);
        // Signal only this still-owned, unreaped child, never a saved group id.
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!absent, "a live group was treated as quiescent");
        assert_eq!(
            checked_active,
            Some(true),
            "a live group protects children even when its recorded leader is absent"
        );
        assert!(gate_process_group_absent(process_group));
        assert_eq!(checked_gate_record_active(&record), Some(false));
    }

    #[test]
    fn gate_command_drains_stdout_and_stderr_into_the_bounded_log() {
        let root = tempfile::tempdir().unwrap();
        init_repo(root.path());
        let log_dir = root.path().join(".aethyme/logs/gates");
        let run_dir = root.path().join(".aethyme/run");
        std::fs::create_dir_all(&log_dir).unwrap();
        std::fs::create_dir_all(&run_dir).unwrap();
        let log_path = log_dir.join("gate.log");
        let environment = GateEnvironment::default();
        let progress = Lines::default();
        let database = std::cell::OnceCell::new();
        let labels = crate::gate_debris::GateRunLabels::new("bounded-output", None, "synthetic");
        let producer = match crate::file_lock::artifact_use::begin_artifact_use(
            root.path(),
            root.path(),
            0,
            "gate-test:0:child-settlement",
        )
        .unwrap()
        {
            crate::file_lock::artifact_use::ArtifactUseAdmission::Admitted(producer) => *producer,
            crate::file_lock::artifact_use::ArtifactUseAdmission::ProtocolUnavailable => {
                panic!("Unix test filesystem should support directory sync")
            }
        };
        let mut artifact_use = GateArtifactUseGuard::with_producer(producer);
        let status = run_gate_command(
            "printf stdout; printf stderr >&2",
            command_context(
                root.path(),
                &run_dir,
                &log_path,
                &environment,
                &progress,
                &database,
                &labels,
            ),
            &mut artifact_use,
        )
        .unwrap();

        assert_eq!(status.exit_code, Some(0));
        assert_eq!(status.output_bytes, 12);
        assert!(status.first_output_ms.is_some());
        assert!(status.capture_error.is_none());
        let log = std::fs::read_to_string(log_path).unwrap();
        assert!(log.contains("stdout"));
        assert!(log.contains("stderr"));
        drop(artifact_use);
        assert!(matches!(
            crate::file_lock::artifact_use::try_artifact_use_reclaimer(root.path(), root.path())
                .unwrap(),
            crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(_)
        ));
        assert!(
            std::fs::metadata(log_dir.join("gate.log")).unwrap().len()
                <= bounded_log::MAX_LOG_BYTES
        );
    }

    #[test]
    fn gate_command_drains_both_streams_past_the_log_cap() {
        const STREAM_BYTES: u64 = 3_000_000;

        let root = tempfile::tempdir().unwrap();
        init_repo(root.path());
        let log_dir = root.path().join(".aethyme/logs/gates");
        let run_dir = root.path().join(".aethyme/run");
        std::fs::create_dir_all(&log_dir).unwrap();
        std::fs::create_dir_all(&run_dir).unwrap();
        let log_path = log_dir.join("gate.log");
        let environment = GateEnvironment::default();
        let progress = Lines::default();
        let database = std::cell::OnceCell::new();
        let labels = crate::gate_debris::GateRunLabels::new("bounded-output", None, "synthetic");
        let outcome = run_gate_command(
            "head -c 3000000 /dev/zero; head -c 3000000 /dev/zero >&2",
            command_context(
                root.path(),
                &run_dir,
                &log_path,
                &environment,
                &progress,
                &database,
                &labels,
            ),
            &mut GateArtifactUseGuard::without_marker(),
        )
        .unwrap();

        assert_eq!(outcome.exit_code, Some(0));
        assert_eq!(outcome.output_bytes, STREAM_BYTES * 2);
        assert!(outcome.capture_error.is_none());
        assert!(
            std::fs::metadata(&log_path).unwrap().len() <= bounded_log::MAX_LOG_BYTES,
            "the complete output count must not imply an unbounded log"
        );
    }

    #[test]
    fn descendant_held_output_pipe_is_bounded_and_never_a_pass() {
        let root = tempfile::tempdir().unwrap();
        init_repo(root.path());
        let log_dir = root.path().join(".aethyme/logs/gates");
        let run_dir = root.path().join(".aethyme/run");
        std::fs::create_dir_all(&log_dir).unwrap();
        std::fs::create_dir_all(&run_dir).unwrap();
        let log_path = log_dir.join("gate.log");
        let environment = GateEnvironment::default();
        let progress = Lines::default();
        let database = std::cell::OnceCell::new();
        let labels = crate::gate_debris::GateRunLabels::new("bounded-output", None, "synthetic");
        let outcome = run_gate_command(
            "(/bin/sleep 3) & printf finished; exit 0",
            command_context(
                root.path(),
                &run_dir,
                &log_path,
                &environment,
                &progress,
                &database,
                &labels,
            ),
            &mut GateArtifactUseGuard::without_marker(),
        )
        .unwrap();
        let (status, class, exit) = classify_gate_result("sh -c gate", &log_path, Ok(outcome));
        assert_eq!(status, GateStatus::Error);
        assert_eq!(class, Some(GateFailureClass::Environment));
        assert_eq!(exit, Some(0));
        assert_eq!(cached_failure_class(status), None);
        assert!(std::fs::metadata(&log_path).unwrap().len() <= bounded_log::MAX_LOG_BYTES);
        std::thread::sleep(Duration::from_secs(2));
    }

    #[test]
    fn bounded_prepared_command_rechecks_deadline_before_spawn() {
        let root = tempfile::tempdir().unwrap();
        let mut command = std::process::Command::new("/bin/sh");
        command
            .args(["-c", "touch dispatched"])
            .current_dir(root.path());
        let allowance = Some(Instant::now() - Duration::from_secs(1));
        let error = match spawn_gate_command(&mut command, allowance) {
            Err(error) => error,
            Ok(mut child) => {
                let status = child
                    .wait()
                    .expect("reap the test-owned unexpected dispatch");
                panic!("expired allowance dispatched a child: {status}");
            }
        };
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert!(!root.path().join("dispatched").exists());
    }

    #[derive(Default)]
    struct Lines(std::sync::Mutex<Vec<String>>);

    impl GateProgressSink for Lines {
        fn report(&self, line: &str) {
            self.0.lock().unwrap().push(line.to_string());
        }
    }

    struct SequencedAdmissionHost {
        samples: Vec<Option<crate::gate_admission::LoadSample>>,
        next: std::cell::Cell<usize>,
    }

    impl SequencedAdmissionHost {
        fn new(samples: Vec<Option<crate::gate_admission::LoadSample>>) -> Self {
            Self {
                samples,
                next: std::cell::Cell::new(0),
            }
        }
    }

    impl crate::gate_admission::AdmissionHost for SequencedAdmissionHost {
        fn sample(&self) -> Option<crate::gate_admission::LoadSample> {
            let index = self.next.get().min(self.samples.len().saturating_sub(1));
            self.next.set(self.next.get().saturating_add(1));
            self.samples.get(index).copied().flatten()
        }

        fn sleep(&self, _duration: Duration) {}
    }

    /// A gate queued behind another names the holder and keeps saying so,
    /// instead of one line followed by minutes of silence.
    #[test]
    fn a_gate_waiting_for_an_owner_lock_names_its_holder_and_keeps_reporting() {
        let owners = tempfile::tempdir().unwrap();
        let paths = vec!["src/lib.rs".to_string()];
        let quiet = Lines::default();
        let held = GateOwnerLocks::acquire(
            owners.path(),
            "unit",
            &paths,
            &format!("s812 since={}", crate::clock::epoch_ms() - 190_000),
            Duration::from_millis(100),
            &quiet,
            (owners.path(), Some(812)),
        )
        .unwrap();
        assert!(
            quiet.0.lock().unwrap().is_empty(),
            "a free lock reported a wait"
        );

        let lines = std::sync::Arc::new(Lines::default());
        let waiter_lines = std::sync::Arc::clone(&lines);
        let directory = owners.path().to_path_buf();
        let waiter = std::thread::spawn(move || {
            GateOwnerLocks::acquire(
                &directory,
                "unit",
                &paths,
                "s813 since=0",
                Duration::from_millis(100),
                waiter_lines.as_ref(),
                (directory.as_path(), Some(813)),
            )
            .unwrap()
        });
        // Polls every 250ms, reporting at once and then every 100ms of waiting.
        std::thread::sleep(Duration::from_millis(800));
        let waiting = crate::waiters::current_waiters(owners.path(), crate::clock::epoch_ms());
        drop(held);
        drop(waiter.join().unwrap());
        assert_eq!(waiting.len(), 1, "{waiting:?}");
        assert_eq!(waiting[0].session_id, Some(813));
        assert_eq!(waiting[0].kind, crate::waiters::WAIT_GATE_OWNER_LOCK);
        assert!(
            waiting[0].holder.starts_with("held by session 812 for 3m1"),
            "{}",
            waiting[0].holder
        );
        assert!(
            crate::waiters::current_waiters(owners.path(), crate::clock::epoch_ms()).is_empty(),
            "a taken owner lock is no longer waited for"
        );

        let lines = lines.0.lock().unwrap().clone();
        assert!(
            lines.len() >= 3,
            "the wait was reported only {} time(s)",
            lines.len()
        );
        assert!(
            lines[0].starts_with("gate unit waiting for an owner lock held by session 812 for 3m1"),
            "{}",
            lines[0]
        );
    }

    #[test]
    fn an_owner_lock_without_a_recorded_holder_is_still_described() {
        let owners = tempfile::tempdir().unwrap();
        let path = owners.path().join("legacy.lock");
        std::fs::write(&path, b"").unwrap();
        assert_eq!(describe_owner_lock_holder(&path), "another gate run");
        std::fs::write(&path, b"p4242 since=nope").unwrap();
        assert_eq!(describe_owner_lock_holder(&path), "process 4242");
    }

    /// Allocate, record the directory name, and delete it again -- what a
    /// finished gate leaves behind for the next one on the same owner paths.
    fn released_broker_db_name(run_dir: &Path, seed: u64, owner_pid: u32) -> std::ffi::OsString {
        fastrand::seed(seed);
        let directory = isolated_broker_db_dir(run_dir, owner_pid).unwrap();
        directory.path().file_name().unwrap().to_owned()
    }

    /// The mechanism behind #430: fastrand has no OS entropy, so two workers
    /// seeded in the same clock tick draw the same tempfile names, and a
    /// deleted directory's name comes straight back.
    #[test]
    fn identical_seeds_repeat_the_same_broker_database_directory() {
        let run_dir = tempfile::tempdir().unwrap();
        assert_eq!(
            released_broker_db_name(run_dir.path(), 430, 100),
            released_broker_db_name(run_dir.path(), 430, 100),
        );
    }

    #[test]
    fn identically_seeded_workers_get_distinct_broker_database_directories() {
        let run_dir = tempfile::tempdir().unwrap();
        assert_ne!(
            released_broker_db_name(run_dir.path(), 430, 100),
            released_broker_db_name(run_dir.path(), 430, 200),
            "a second worker recreated the first worker's database directory"
        );
    }

    /// A failure that ends below the admission floor is host starvation; an
    /// unknown reading or one above the floor leaves the verdict alone (#288).
    #[test]
    fn only_a_failure_that_ends_below_the_floor_is_starvation() {
        use crate::disk_headroom::{DiskHeadroom, MIN_GATE_HEADROOM_INODES};
        let reading = |bytes, inodes| Some(DiskHeadroom { bytes, inodes });
        assert!(starved_after_start(None).is_none());
        assert!(starved_after_start(reading(crate::DEFAULT_GATE_HEADROOM_BYTES, None)).is_none());
        assert!(
            starved_after_start(reading(
                crate::DEFAULT_GATE_HEADROOM_BYTES,
                Some(MIN_GATE_HEADROOM_INODES)
            ))
            .is_none()
        );
        let note = starved_after_start(reading(1024, None)).unwrap();
        assert!(note.contains("host starvation"), "{note}");
        assert!(note.contains("0.0 GiB"), "{note}");
        // A build can run out of inodes with bytes to spare (#471).
        let note = starved_after_start(reading(
            crate::DEFAULT_GATE_HEADROOM_BYTES,
            Some(MIN_GATE_HEADROOM_INODES - 1),
        ))
        .unwrap();
        assert!(note.contains("free inodes fell to 99999"), "{note}");
    }

    #[test]
    fn the_environment_header_names_load_cpus_and_free_disk_or_says_unknown() {
        let known = GateEnvironment {
            load_avg_1m_start: Some(12.34),
            load_avg_1m_end: Some(3.0),
            cpu_count: Some(10),
            free_disk_bytes_start: Some(23 * 1024 * 1024 * 1024 + 400 * 1024 * 1024),
            free_disk_bytes_end: None,
        };
        assert_eq!(
            gate_environment_note(&known),
            "aethyme gate environment: load 1m 12.3/10 cpus, 23.4 GiB free\n"
        );
        // An unreadable value is stated as unknown, not as zero, and never
        // stops the header from being written.
        assert_eq!(
            gate_environment_note(&GateEnvironment::default()),
            "aethyme gate environment: load 1m unknown, free disk unknown\n"
        );
        assert!(
            gate_environment_note(&known).starts_with(crate::git::SUBPROCESS_PATH_NOTE_PREFIX),
            "the failure-tail renderer holds lines out by this prefix"
        );
    }

    #[test]
    fn this_platform_reports_load_and_cpus() {
        assert!(load_average_1m().is_some_and(|load| load >= 0.0));
        assert!(logical_cpu_count().is_some_and(|cpus| cpus >= 1));
    }

    #[test]
    fn bounded_native_owner_wait_defers_without_starting_a_command() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        init_repo(&root);
        let gates = parse_gates("[[gate]]\nname='bounded'\ncommand='touch .gate-started'\ntimeout_seconds=1\ncache=false\n").unwrap();
        let checkout = GitRepo::discover(&root).unwrap();
        let mut store = BrokerStore::open(&root.join(".aethyme/broker.db")).unwrap();
        let changed = vec!["file.txt".to_string()];
        let selections = select_gates(&gates, &changed);
        let progress = Lines::default();
        let owners = running_dir(&root).join("owners");
        let held = GateOwnerLocks::acquire(
            &owners,
            "bounded",
            &selections[0].owner_paths,
            "another live native run",
            Duration::from_secs(1),
            &progress,
            (&root, None),
        )
        .unwrap();
        let start = Instant::now();
        let outcome = run_affected_bounded(
            &mut store,
            &root,
            &checkout,
            &gates,
            &changed,
            Duration::from_millis(150),
        )
        .unwrap();
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "owner admission was not bounded"
        );
        assert_eq!(outcome.len(), 1);
        assert!(outcome[0].is_host_fault());
        assert_eq!(outcome[0].exit_code, None);
        assert!(!root.join(".gate-started").exists());
        drop(held);
        assert!(crate::waiters::current_waiters(&root, crate::clock::epoch_ms()).is_empty());
    }

    #[test]
    fn sustained_host_load_defers_without_spawning_and_retry_runs_after_recovery() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        init_repo(&root);
        let gates = parse_gates(
            "[[gate]]\nname='heavy'\ncommand='touch .gate-started'\n\
             cost=3\nresource_wait_seconds=6\n",
        )
        .unwrap();
        let checkout = GitRepo::discover(&root).unwrap();
        let mut store = BrokerStore::open(&root.join(".aethyme/broker.db")).unwrap();
        let progress = Lines::default();
        let changed = vec!["file.txt".to_string()];
        let selections = select_gates(&gates, &changed);
        let host = SequencedAdmissionHost::new(vec![Some(crate::gate_admission::LoadSample {
            load_1m: 90.0,
            cpus: 10,
        })]);

        let deferred = run_selections(
            &mut store,
            &root,
            &checkout,
            selections,
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
        )
        .unwrap();

        assert_eq!(deferred.len(), 1);
        assert_eq!(deferred[0].status, GateStatus::Error);
        assert_eq!(
            deferred[0].failure_class,
            Some(GateFailureClass::ResourceContention)
        );
        assert!(deferred[0].is_host_fault());
        assert!(deferred[0].wait_duration_ms.is_some());
        assert!(!root.join(".gate-started").exists());
        let diagnostic = std::fs::read_to_string(deferred[0].log_path.as_ref().unwrap()).unwrap();
        assert!(diagnostic.contains("for 6s"), "{diagnostic}");
        assert!(diagnostic.contains("load 1m 90.0/10 cpus"), "{diagnostic}");
        assert!(diagnostic.contains("max 3.00"), "{diagnostic}");
        assert!(diagnostic.contains("retry"), "{diagnostic}");

        let selections = select_gates(&gates, &changed);
        let recovered_host = SequencedAdmissionHost::new(vec![
            Some(crate::gate_admission::LoadSample {
                load_1m: 90.0,
                cpus: 10,
            }),
            Some(crate::gate_admission::LoadSample {
                load_1m: 20.0,
                cpus: 10,
            }),
        ]);
        let retried = run_selections(
            &mut store,
            &root,
            &checkout,
            selections,
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &recovered_host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
        )
        .unwrap();

        assert_eq!(retried.len(), 1);
        assert_eq!(retried[0].status, GateStatus::Pass);
        assert!(!retried[0].cached, "a deferred result must not be cached");
        assert!(root.join(".gate-started").exists());
    }

    #[test]
    fn assertion_failure_after_load_recovers_remains_a_gate_verdict() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        init_repo(&root);
        let gates = parse_gates(
            "[[gate]]\nname='assertion'\ncommand='echo assertion-failed; exit 1'\n\
             cost=3\nresource_wait_seconds=6\n",
        )
        .unwrap();
        let checkout = GitRepo::discover(&root).unwrap();
        let mut store = BrokerStore::open(&root.join(".aethyme/broker.db")).unwrap();
        let changed = vec!["file.txt".to_string()];
        let host = SequencedAdmissionHost::new(vec![
            Some(crate::gate_admission::LoadSample {
                load_1m: 90.0,
                cpus: 10,
            }),
            Some(crate::gate_admission::LoadSample {
                load_1m: 20.0,
                cpus: 10,
            }),
        ]);

        let progress = Lines::default();
        let outcomes = run_selections(
            &mut store,
            &root,
            &checkout,
            select_gates(&gates, &changed),
            None,
            CachePolicy::Bypass,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &progress,
                admission_host: &host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
        )
        .unwrap();

        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Fail);
        assert_eq!(
            outcomes[0].failure_class,
            Some(GateFailureClass::TestFailure)
        );
        assert!(!outcomes[0].is_host_fault());
    }

    fn pid_record(pgid: i32, start: Option<u64>) -> GatePidRecord {
        GatePidRecord {
            pgid,
            tree: "tree".to_string(),
            pid: Some(pgid),
            start,
            run: None,
            checkout: None,
        }
    }

    #[test]
    fn a_cancellation_that_cannot_be_recorded_is_an_error_and_keeps_the_pidfile() {
        let root = tempfile::tempdir().unwrap();
        let database = root.path().join("broker.db");
        let mut store = BrokerStore::open(&database).unwrap();
        rusqlite::Connection::open(&database)
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER refuse_gate_results BEFORE INSERT ON gate_results
                 BEGIN SELECT RAISE(ABORT, 'simulated gate result write failure'); END;",
            )
            .unwrap();
        let pidfile = running_dir(root.path()).join("7-slow.pid");
        std::fs::create_dir_all(pidfile.parent().unwrap()).unwrap();
        // pgid 1 is never signalled, so no real process group is touched.
        std::fs::write(&pidfile, pid_record(1, None).render()).unwrap();

        let error = cancel_obsolete_runs(&mut store, root.path(), 7, "current tree")
            .expect_err("a cancellation whose result was not recorded must not report success");

        assert!(
            error
                .to_string()
                .contains("simulated gate result write failure"),
            "the store's error must surface: {error}"
        );
        assert!(
            pidfile.exists(),
            "the pidfile must survive so a later pass can record the cancellation"
        );
    }

    #[test]
    fn the_callers_own_group_and_init_are_never_signalled() {
        for pgid in [-1, 0, 1] {
            assert_eq!(
                signal_target(&pid_record(pgid, Some(7)), Some(7)),
                Err(SignalRefusal::ReservedGroup(pgid))
            );
        }
    }

    #[test]
    fn a_reused_pid_is_not_signalled() {
        assert_eq!(
            signal_target(&pid_record(4242, Some(100)), Some(200)),
            Err(SignalRefusal::StartTimeMismatch {
                recorded: 100,
                live: 200
            })
        );
        assert_eq!(
            signal_target(&pid_record(4242, Some(100)), None),
            Err(SignalRefusal::ProcessGone)
        );
    }

    #[test]
    fn a_pidfile_without_a_start_time_is_not_signalled() {
        let legacy = GatePidRecord::parse("4242 abc123").unwrap();
        assert_eq!(legacy.pid, None);
        assert_eq!(legacy.start, None);
        assert_eq!(
            signal_target(&legacy, Some(100)),
            Err(SignalRefusal::UnrecordedStartTime)
        );
    }

    #[test]
    fn the_recorded_process_is_signalled() {
        assert_eq!(
            signal_target(&pid_record(4242, Some(100)), Some(100)),
            Ok(4242)
        );
    }

    #[test]
    fn a_pidfile_round_trips_and_stays_readable_by_two_field_readers() {
        let record = pid_record(4242, Some(99));
        let rendered = record.render();
        assert_eq!(GatePidRecord::parse(&rendered), Some(record));
        let mut legacy_reader = rendered.split_whitespace();
        assert_eq!(legacy_reader.next(), Some("4242"));
        assert_eq!(legacy_reader.next(), Some("tree"));
        let unknown = pid_record(4242, None);
        assert_eq!(GatePidRecord::parse(&unknown.render()), Some(unknown));
    }

    #[test]
    fn the_live_start_time_identifies_this_process() {
        let me = std::process::id() as i32;
        let first = process_start_time(me).expect("this process has a start time");
        assert_eq!(process_start_time(me), Some(first));
        assert_eq!(process_start_time(0), None);
    }

    #[test]
    fn linux_start_time_is_field_22_even_with_spaces_in_the_name() {
        let stat = "123 (a (weird) name) S 1 123 123 0 -1 4194560 100 0 0 0 \
                    5 6 0 0 20 0 1 0 987654 1000 10";
        assert_eq!(linux_stat_start_time(stat), Some(987_654));
        assert_eq!(linux_stat_start_time("garbage"), None);
    }

    #[test]
    fn a_gate_pidfile_is_published_whole_and_leaves_no_temporary() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("7-lint.pid");
        let record = pid_record(4242, Some(1));
        write_gate_pidfile(&path, &record).unwrap();
        assert_eq!(
            GatePidRecord::parse(&std::fs::read_to_string(&path).unwrap()),
            Some(record)
        );
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn bounded_gate_evidence_refuses_a_fifo_owner_lock_without_waiting() {
        use std::os::unix::ffi::OsStrExt;

        let root = tempfile::tempdir().unwrap();
        let owners = running_dir(root.path()).join("owners");
        std::fs::create_dir_all(&owners).unwrap();
        let path = owners.join("gate.lock");
        let encoded = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: `encoded` is a NUL-terminated path inside this live TempDir.
        assert_eq!(unsafe { libc::mkfifo(encoded.as_ptr(), 0o600) }, 0);
        let pidfile = running_dir(root.path()).join("gate.pid");
        let encoded_pidfile = std::ffi::CString::new(pidfile.as_os_str().as_bytes()).unwrap();
        // SAFETY: `encoded_pidfile` is a NUL-terminated path inside this live TempDir.
        assert_eq!(unsafe { libc::mkfifo(encoded_pidfile.as_ptr(), 0o600) }, 0);

        let started = Instant::now();
        assert!(matches!(
            read_gate_pidfile_until(&pidfile, &mut || false),
            Ok(None)
        ));
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(matches!(
            read_gate_pidfile_until(&pidfile, &mut || true),
            Err(())
        ));

        let started = Instant::now();
        let evidence = running_gate_evidence_until(root.path(), || false, Some(8))
            .expect("the bounded inventory should complete");

        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(
            evidence
                .iter()
                .any(|item| { item.contains("gate owner lock gate.lock cannot be opened") })
        );
        assert!(
            evidence
                .iter()
                .any(|item| item.contains("gate pidfile gate.pid is unreadable"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn checked_session_gate_inventory_refuses_unknown_or_incomplete_evidence() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            checked_running_session_gates_until(root.path(), 7, || false, 8),
            Some(Vec::new())
        );
        assert_eq!(
            checked_running_session_gates_until(root.path(), 7, || true, 8),
            None
        );
        std::fs::create_dir_all(running_dir(root.path())).unwrap();
        std::fs::write(running_dir(root.path()).join("7-check.pid"), "malformed").unwrap();
        assert_eq!(
            checked_running_session_gates_until(root.path(), 7, || false, 8),
            None
        );
        assert_eq!(
            checked_running_session_gates_until(root.path(), 7, || false, 0),
            None
        );
        assert_eq!(
            checked_running_session_gates_until(root.path(), 8, || false, 8),
            Some(Vec::new()),
            "unrelated session records do not become a global blocker"
        );
        std::fs::remove_file(running_dir(root.path()).join("7-check.pid")).unwrap();
        std::fs::remove_dir(running_dir(root.path())).unwrap();
        std::fs::write(running_dir(root.path()), "not a directory").unwrap();
        assert_eq!(
            checked_running_session_gates_until(root.path(), 7, || false, 8),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn checked_session_gate_inventory_rejects_symlinked_witness_directories_and_files() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join(".aethyme/run")).unwrap();
        std::os::unix::fs::symlink("missing", running_dir(root.path())).unwrap();
        assert_eq!(
            checked_running_session_gates_until(root.path(), 7, || false, 8),
            None
        );
        std::fs::remove_file(running_dir(root.path())).unwrap();
        std::fs::create_dir_all(running_dir(root.path())).unwrap();
        std::os::unix::fs::symlink("missing", running_dir(root.path()).join("7-check.pid"))
            .unwrap();
        assert_eq!(
            checked_running_session_gates_until(root.path(), 7, || false, 8),
            None
        );
    }

    #[test]
    fn checked_gate_pid_parser_preserves_legacy_records_and_refuses_ambiguous_fields() {
        let checkout = encode_gate_checkout(Path::new("/work/checkout"));
        for valid in [
            "42 tree".to_string(),
            "42 tree 42 100".to_string(),
            "42 tree 42 100 run-id".to_string(),
            "42 tree 42 100 run-id -".to_string(),
            format!("42 tree 42 100 run-id {checkout}"),
        ] {
            assert!(parse_checked_gate_pid_record(&valid).is_some(), "{valid}");
        }
        for invalid in [
            "0 tree".to_string(),
            "-42 tree".to_string(),
            "1 tree".to_string(),
            "42 tree nope 100".to_string(),
            "42 tree 0 100".to_string(),
            "42 tree 42 nope".to_string(),
            "42 tree 42 100 run-id extra".to_string(),
            "42 tree 42 100 run-id +f".to_string(),
            format!("42 tree 42 100 run-id {checkout} extra"),
        ] {
            assert!(
                parse_checked_gate_pid_record(&invalid).is_none(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn a_pidfile_records_its_checkout_and_older_records_name_none() {
        let checkout = PathBuf::from("/work/with space/checkout-2");
        let record = GatePidRecord {
            checkout: Some(checkout.clone()),
            ..pid_record(4242, Some(99))
        };
        let rendered = record.render();
        assert_eq!(rendered.split_whitespace().count(), 6, "{rendered}");
        let parsed = GatePidRecord::parse(&rendered).unwrap();
        assert_eq!(parsed.checkout, Some(checkout));
        assert_eq!(parsed, record);
        // Older readers keep reading the fields they know.
        assert_eq!(rendered.split_whitespace().nth(4), Some("-"));
        // Five fields (an older binary) or an undecodable sixth: no checkout.
        assert_eq!(
            GatePidRecord::parse("42 tree 42 100 run").unwrap().checkout,
            None
        );
        assert_eq!(
            GatePidRecord::parse("42 tree 42 100 run zz")
                .unwrap()
                .checkout,
            None
        );
        assert_eq!(
            GatePidRecord::parse(&format!(
                "42 tree 42 100 run {}",
                encode_gate_checkout(Path::new("relative"))
            ))
            .unwrap()
            .checkout,
            None,
            "a relative path is not a checkout"
        );
    }

    #[test]
    fn an_owner_lock_holder_line_names_its_checkout_only_while_complete_and_current() {
        let checkout = Path::new("/work/checkout");
        let line = gate_owner_holder_record("s12-unit", 1, Some(checkout));
        assert_eq!(gate_owner_holder_session(&line), Some(12));
        assert_eq!(
            verified_gate_owner_holder_checkout(&line),
            Some(checkout.to_path_buf())
        );
        // Older readers still find the worker and `since=`.
        assert!(
            describe_owner_lock_holder_text(&line).starts_with("s12-unit for "),
            "{}",
            describe_owner_lock_holder_text(&line)
        );
        // An older binary's line, a line cut short mid-write, and no checkout.
        assert_eq!(
            verified_gate_owner_holder_checkout("s12-unit since=1"),
            None
        );
        assert_eq!(
            verified_gate_owner_holder_checkout(line.trim_end_matches(" end")),
            None
        );
        assert_eq!(
            verified_gate_owner_holder_checkout(&gate_owner_holder_record("s12-unit", 1, None)),
            None
        );
        // A holder process that is gone, or a PID now naming another process.
        let me = std::process::id() as i32;
        let start = process_start_time(me).unwrap();
        let hex = encode_gate_checkout(checkout);
        assert_eq!(
            verified_gate_owner_holder_checkout(&format!(
                "s12-unit since=1 pid={me} start={} checkout={hex} end",
                start + 1
            )),
            None
        );
        assert_eq!(
            verified_gate_owner_holder_checkout(&format!(
                "s12-unit since=1 pid={me} start=- checkout={hex} end"
            )),
            None
        );
        assert_eq!(
            verified_gate_owner_holder_checkout(&format!(
                "s12-unit since=1 pid={me} start={start} checkout={hex} checkout={hex} end"
            )),
            None,
            "an ambiguous line names no checkout"
        );
        assert_eq!(gate_owner_holder_session("p77-unit since=1"), None);
    }

    #[cfg(unix)]
    #[test]
    fn gate_witnesses_name_the_checkout_of_a_held_owner_lock_and_clear_it_on_release() {
        let root = tempfile::tempdir().unwrap();
        let owners = running_dir(root.path()).join("owners");
        let checkout = root.path().join("checkout");
        let paths = vec!["src/lib.rs".to_string()];
        let quiet = Lines::default();
        let held = GateOwnerLocks::acquire(
            &owners,
            "unit",
            &paths,
            &gate_owner_holder_record("s12-unit", 1, Some(&checkout)),
            Duration::from_secs(60),
            &quiet,
            (root.path(), Some(12)),
        )
        .unwrap();
        let witnesses = running_gate_witnesses_until(root.path(), || false, None).unwrap();
        assert_eq!(witnesses.len(), 1, "{witnesses:?}");
        assert_eq!(witnesses[0].session_id, Some(12));
        assert_eq!(
            witnesses[0].checkout,
            GateWitnessCheckout::Recorded(checkout.clone())
        );
        assert_eq!(
            running_gate_evidence(root.path()),
            vec![witnesses[0].evidence.clone()],
            "the plain scan reports the same witnesses"
        );
        let lock_file = std::fs::read_dir(&owners)
            .unwrap()
            .flatten()
            .find(|entry| entry.file_name().to_string_lossy().ends_with(".lock"))
            .unwrap()
            .path();
        drop(held);
        assert_eq!(
            std::fs::read_to_string(&lock_file).unwrap(),
            "",
            "a released lock keeps no holder line a later run could be mistaken for"
        );

        // An older binary's holder line: held, but owner unknown.
        let held = GateOwnerLocks::acquire(
            &owners,
            "unit",
            &paths,
            "s12-unit since=1",
            Duration::from_secs(60),
            &quiet,
            (root.path(), Some(12)),
        )
        .unwrap();
        let witnesses = running_gate_witnesses_until(root.path(), || false, None).unwrap();
        assert_eq!(witnesses.len(), 1, "{witnesses:?}");
        assert_eq!(witnesses[0].checkout, GateWitnessCheckout::Unknown);
        drop(held);
        assert!(
            running_gate_witnesses_until(root.path(), || false, None)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_partial_owner_lock_acquisition_clears_the_lines_it_wrote() {
        let root = tempfile::tempdir().unwrap();
        let owners = running_dir(root.path()).join("owners");
        let quiet = Lines::default();
        let checkout = root.path().join("checkout");
        // Hold the second scope's lock: the first is taken, the second times out.
        let blocker = GateOwnerLocks::acquire(
            &owners,
            "unit",
            &["b".to_string()],
            "s9-unit since=1",
            Duration::from_secs(60),
            &quiet,
            (root.path(), Some(9)),
        )
        .unwrap();
        let error = GateOwnerLocks::acquire_bounded(
            &owners,
            "unit",
            &["a".to_string(), "b".to_string()],
            &gate_owner_holder_record("s12-unit", 1, Some(&checkout)),
            Duration::from_secs(60),
            &quiet,
            (root.path(), Some(12)),
            Some(Instant::now() + Duration::from_millis(600)),
        )
        .err()
        .expect("the second lock times out");
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        let first = gate_owner_lock_paths(&owners, "unit", &["a".to_string()]).remove(0);
        assert!(first.is_file(), "the first lock was taken");
        assert_eq!(
            std::fs::read_to_string(&first).unwrap(),
            "",
            "a lock released after a partial acquisition keeps no holder line"
        );
        drop(blocker);
    }

    #[cfg(unix)]
    #[test]
    fn the_session_inventory_reads_every_session_once_and_matches_the_single_session_read() {
        let root = tempfile::tempdir().unwrap();
        let run_dir = running_dir(root.path());
        let me = std::process::id() as i32;
        write_gate_pidfile(&run_dir.join("7-unit.pid"), &pid_record(me, None)).unwrap();
        std::fs::write(run_dir.join("8-unit.pid"), "malformed").unwrap();
        // Not session pidfiles: a leading zero, a non-numeric owner.
        std::fs::write(run_dir.join("07-unit.pid"), "malformed").unwrap();
        std::fs::write(run_dir.join("cargo-test.pid"), "malformed").unwrap();
        let inventory = checked_session_gate_inventory_all_until(root.path(), || false, 64)
            .expect("a stable directory reads");
        for session in [7, 8, 9] {
            assert_eq!(
                inventory.session(session),
                checked_running_session_gates_until(root.path(), session, || false, 64),
                "session {session}"
            );
        }
        assert_eq!(inventory.session(7), Some(vec!["unit".to_string()]));
        assert_eq!(inventory.session(8), None);
        assert_eq!(inventory.session(9), Some(Vec::new()));
        assert_eq!(inventory.session(0), None);
        assert_eq!(
            checked_session_gate_inventory_all_until(root.path(), || false, 2),
            None,
            "an exhausted entry budget is unknown"
        );
    }

    #[test]
    fn gate_witnesses_name_the_session_and_checkout_of_a_live_pidfile() {
        let root = tempfile::tempdir().unwrap();
        let run_dir = running_dir(root.path());
        let me = std::process::id() as i32;
        let checkout = PathBuf::from("/work/checkout");
        write_gate_pidfile(
            &run_dir.join("41-unit.pid"),
            &GatePidRecord {
                checkout: Some(checkout.clone()),
                ..pid_record(me, process_start_time(me))
            },
        )
        .unwrap();
        write_gate_pidfile(&run_dir.join("42-unit.pid"), &pid_record(me, None)).unwrap();
        std::fs::write(run_dir.join("43-unit.pid"), "malformed").unwrap();
        let witnesses = running_gate_witnesses_until(root.path(), || false, None).unwrap();
        let by_name = |name: &str| {
            witnesses
                .iter()
                .find(|witness| witness.evidence.contains(name))
                .unwrap_or_else(|| panic!("{name}: {witnesses:?}"))
        };
        assert_eq!(by_name("41-unit.pid").session_id, Some(41));
        assert_eq!(
            by_name("41-unit.pid").checkout,
            GateWitnessCheckout::Recorded(checkout)
        );
        assert_eq!(by_name("42-unit.pid").session_id, Some(42));
        assert_eq!(
            by_name("42-unit.pid").checkout,
            GateWitnessCheckout::Unknown
        );
        assert_eq!(by_name("43-unit.pid").session_id, None);
        assert_eq!(
            by_name("43-unit.pid").checkout,
            GateWitnessCheckout::Unknown
        );
        assert_eq!(gate_pidfile_session("cargo-test.pid"), None);
        assert_eq!(gate_pidfile_session("0-unit.pid"), None);
    }

    #[test]
    fn bounded_gate_evidence_treats_only_missing_directories_as_empty() {
        let root = tempfile::tempdir().unwrap();
        let run_dir = running_dir(root.path());

        assert_eq!(
            running_gate_evidence_until(root.path(), || false, Some(8)),
            Some(Vec::new()),
            "a positively absent run directory is empty"
        );

        std::fs::create_dir_all(run_dir.parent().unwrap()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            symlink("missing", &run_dir).unwrap();
            assert_eq!(
                running_gate_evidence_until(root.path(), || false, Some(8)),
                None,
                "a dangling run-directory symlink is not an absent directory"
            );
            std::fs::remove_file(&run_dir).unwrap();
        }
        std::fs::write(&run_dir, b"not a directory").unwrap();
        assert_eq!(
            running_gate_evidence_until(root.path(), || false, Some(8)),
            None,
            "an unreadable run directory makes the bounded inventory unknown"
        );

        std::fs::remove_file(&run_dir).unwrap();
        std::fs::create_dir_all(&run_dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            symlink("missing", run_dir.join("owners")).unwrap();
            assert_eq!(
                running_gate_evidence_until(root.path(), || false, Some(8)),
                None,
                "a dangling owner-directory symlink is not an absent directory"
            );
            std::fs::remove_file(run_dir.join("owners")).unwrap();
        }
        std::fs::write(run_dir.join("owners"), b"not a directory").unwrap();
        assert_eq!(
            running_gate_evidence_until(root.path(), || false, Some(8)),
            None,
            "an unreadable owner directory makes the bounded inventory unknown"
        );
    }

    #[test]
    fn unbounded_gate_evidence_holds_cache_on_pidfile_read_error() {
        let root = tempfile::tempdir().unwrap();
        let run_dir = running_dir(root.path());
        std::fs::create_dir_all(&run_dir).unwrap();
        let pidfile = run_dir.join("gate.pid");
        std::fs::write(&pidfile, [0xff]).unwrap();

        let evidence = running_gate_evidence(root.path());
        assert!(
            evidence
                .iter()
                .any(|item| item == "gate pidfile gate.pid is unreadable"),
            "an unbounded read error must be evidence, not a panic: {evidence:?}"
        );
        assert_eq!(
            running_gate_evidence_until(root.path(), || false, Some(8)),
            None,
            "a bounded read error leaves the inventory incomplete"
        );
    }

    #[test]
    fn a_failing_gate_log_survives_a_later_pass_on_the_same_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let shared = tmp.path().join("cargo-test-8b88ffbe-s509-cargo-test.log");

        // The failing run writes the shared name, then moves it aside.
        std::fs::write(&shared, "assertion failed: the evidence that matters\n").unwrap();
        let preserved = preserve_failed_gate_log(&shared, GateStatus::Fail);
        assert_ne!(
            preserved, shared,
            "a failing log must not keep the shared name"
        );
        assert!(
            !shared.exists(),
            "the shared name must be free for the next run"
        );

        // The re-run on the unchanged tree lands on the identical shared path.
        std::fs::write(&shared, "test result: ok. 701 passed\n").unwrap();
        let passing = preserve_failed_gate_log(&shared, GateStatus::Pass);

        assert_eq!(passing, shared, "a passing log keeps the shared name");
        assert_eq!(
            std::fs::read_to_string(&preserved).unwrap(),
            "assertion failed: the evidence that matters\n",
            "the pass overwrote the failure it contradicted"
        );
    }

    #[test]
    fn preserving_a_missing_log_reports_the_original_path() {
        let tmp = tempfile::tempdir().unwrap();
        let absent = tmp.path().join("cargo-test-deadbeef-s1-cargo-test.log");

        // A gate can fail before anything is written. The result still has to
        // name a path rather than lose the row to a rename error.
        assert_eq!(preserve_failed_gate_log(&absent, GateStatus::Fail), absent);
    }

    fn write_config(dir: &Path, body: &str) {
        std::fs::create_dir_all(dir.join(".aethyme")).unwrap();
        std::fs::write(dir.join(GATES_CONFIG_RELPATH), body).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn dangling_config_twin_is_not_treated_as_missing_or_fallback() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        write_config(tmp.path(), "[[gate]]\nname='lint'\ncommand='true'\n");
        assert_eq!(load_gates(tmp.path()).unwrap().len(), 1);
        symlink("missing-target", tmp.path().join(".aethyme/gates.yaml")).unwrap();

        assert!(matches!(
            load_gates(tmp.path()),
            Err(GateConfigError::Config(_))
        ));
    }

    fn command_context<'a>(
        root: &'a Path,
        run_dir: &'a Path,
        log_path: &'a Path,
        environment: &'a GateEnvironment,
        progress: &'a Lines,
        broker_database: &'a std::cell::OnceCell<crate::GateBrokerDatabase>,
        run_labels: &'a crate::gate_debris::GateRunLabels,
    ) -> GateCommandContext<'a> {
        GateCommandContext {
            cwd: root,
            comparison_base: None,
            available_bytes: Some(u64::MAX),
            available_inodes: Some(u64::MAX),
            environment,
            log_path,
            run_dir,
            session_id: None,
            gate_name: "bounded-output",
            content_gate_v1: false,
            tree: "synthetic",
            worker_id: "bounded-output-test",
            owner_paths: &[],
            subprocess_path: None,
            configured_timeout_seconds: Some(10),
            timeout_seconds: Some(10),
            absolute_deadline: None,
            started: Instant::now(),
            progress,
            resources: None,
            managed_cache: None,
            broker_database,
            command_process_group: None,
            run_labels,
        }
    }

    fn git_in(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed in {dir:?}");
    }

    /// A repository with one commit, so `worktree add` has something to
    /// check out. No `origin` unless the caller adds one.
    fn init_repo(root: &Path) {
        std::fs::create_dir_all(root).unwrap();
        git_in(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("file.txt"), "fixture\n").unwrap();
        git_in(root, &["add", "-A"]);
        git_in(
            root,
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-qm",
                "fixture",
            ],
        );
    }

    /// #170: the whole point. A linked worktree is not a different
    /// repository, and a gate resource pool declared to serialise two
    /// workers has to reach both of them.
    #[test]
    fn an_origin_less_repository_keys_every_worktree_the_same() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        init_repo(&root);
        let linked = tmp.path().join("linked");
        git_in(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                linked.to_str().unwrap(),
                "-b",
                "side",
            ],
        );

        let primary = repository_key(&GitRepo::discover(&root).unwrap());
        let worktree = repository_key(&GitRepo::discover(&linked).unwrap());

        assert_eq!(primary.1, RepositoryKeySource::MainCheckoutPath);
        assert_eq!(worktree.1, RepositoryKeySource::MainCheckoutPath);
        assert_eq!(
            primary.0, worktree.0,
            "a linked worktree must coordinate under its repository's key"
        );
    }

    /// The inverse hazard, which the old bare-directory-name material had
    /// and nobody filed: over-sharing. Two unrelated checkouts called `app`
    /// hashed to one key, so they would have shared one managed gate cache.
    #[test]
    fn two_origin_less_repositories_with_the_same_name_do_not_share_a_key() {
        let tmp = tempfile::tempdir().unwrap();
        let left = tmp.path().join("one").join("app");
        let right = tmp.path().join("two").join("app");
        init_repo(&left);
        init_repo(&right);

        let left_key = repository_key(&GitRepo::discover(&left).unwrap());
        let right_key = repository_key(&GitRepo::discover(&right).unwrap());

        assert_eq!(left_key.1, RepositoryKeySource::MainCheckoutPath);
        assert_ne!(
            left_key.0, right_key.0,
            "unrelated repositories sharing a directory name must not share a cache"
        );
    }

    /// A *relative* local-path origin is joined onto the resolving
    /// checkout's root, so it disagreed across worktrees for the same reason
    /// the missing-origin fallback did. #170 reported only the second.
    #[test]
    fn a_relative_local_origin_keys_every_worktree_the_same() {
        let tmp = tempfile::tempdir().unwrap();
        let upstream = tmp.path().join("upstream");
        init_repo(&upstream);
        let root = tmp.path().join("app");
        init_repo(&root);
        git_in(&root, &["remote", "add", "origin", "../upstream"]);
        // Deliberately at a different depth from `app`: a sibling would let
        // `../upstream` resolve to the same absolute path from both roots
        // and the test would pass against the unfixed code.
        let linked = tmp.path().join("nested").join("linked");
        git_in(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                linked.to_str().unwrap(),
                "-b",
                "side",
            ],
        );

        let primary = repository_key(&GitRepo::discover(&root).unwrap());
        let worktree = repository_key(&GitRepo::discover(&linked).unwrap());

        assert_eq!(primary.1, RepositoryKeySource::Origin);
        assert_eq!(worktree.1, RepositoryKeySource::Origin);
        assert_eq!(
            primary.0, worktree.0,
            "one origin is one repository, however the URL is spelled"
        );
    }

    /// An absolute origin was already worktree-independent. Asserted so the
    /// anchoring cannot quietly start deriving the key from a path in the
    /// case that was never broken -- that would rotate every real
    /// repository's gate cache.
    #[test]
    fn an_absolute_origin_still_keys_on_the_remote_and_not_the_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let left = tmp.path().join("here");
        let right = tmp.path().join("elsewhere");
        init_repo(&left);
        init_repo(&right);
        for root in [&left, &right] {
            git_in(
                root,
                &[
                    "remote",
                    "add",
                    "origin",
                    "https://example.invalid/org/app.git",
                ],
            );
        }

        let left_key = repository_key(&GitRepo::discover(&left).unwrap());
        let right_key = repository_key(&GitRepo::discover(&right).unwrap());

        assert_eq!(left_key.1, RepositoryKeySource::Origin);
        assert_eq!(
            left_key.0, right_key.0,
            "two clones of one remote are one repository"
        );
        assert_eq!(
            left_key.0,
            sha256_text("example.invalid/org/app"),
            "sanity: the key is still the origin coordination key"
        );
    }

    /// The `unwrap_or(repo)` anchor fallback. A repository that becomes
    /// unreadable between discovery and keying still yields a key: a gate
    /// coordinating under a degraded key beats a gate that cannot start.
    #[test]
    fn an_unreadable_repository_still_yields_a_key() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        init_repo(&root);
        let repo = GitRepo::discover(&root).unwrap();
        std::fs::remove_dir_all(&root).unwrap();

        let (key, source) = repository_key(&repo);

        assert_eq!(source, RepositoryKeySource::MainCheckoutPath);
        assert!(!key.is_empty());
    }

    /// A broken build is not a failing test.
    ///
    /// The regression this pins: a test importing a symbol that had been
    /// renamed never compiled, so no assertion ever ran, yet the result was
    /// filed `Fail` / `TestFailure` -- indistinguishable in the record from a
    /// genuine behavioural failure. The repairs are different, and only the
    /// timing hinted at which one it was.
    #[test]
    fn a_build_that_never_compiled_is_not_a_test_failure() {
        let tmp = tempfile::tempdir().unwrap();

        let build_log = tmp.path().join("build.log");
        std::fs::write(
            &build_log,
            "error[E0432]: unresolved import `aethyme_broker::GraphImpactMode`\n             error: could not compile `aethyme-broker` (test \"gates_e2e\") due to 1 previous error\n",
        )
        .unwrap();
        let (status, class, _) = classify_gate_result(
            "cargo test --workspace",
            &build_log,
            Ok(GateCommandOutcome {
                timed_out: false,
                exit_code: Some(101),
                resource_error: None,
                capture_error: None,
                first_output_ms: None,
                output_bytes: 0,
            }),
        );
        assert_eq!(status, GateStatus::Fail, "the diff is still at fault");
        assert_eq!(class, Some(GateFailureClass::BuildFailure));

        // A run that reached the tests and failed one keeps its old class.
        let test_log = tmp.path().join("test.log");
        std::fs::write(
            &test_log,
            "running 1 test\ntest result: FAILED. 0 passed; 1 failed\n",
        )
        .unwrap();
        let (status, class, _) = classify_gate_result(
            "cargo test --workspace",
            &test_log,
            Ok(GateCommandOutcome {
                timed_out: false,
                exit_code: Some(101),
                resource_error: None,
                capture_error: None,
                first_output_ms: None,
                output_bytes: 0,
            }),
        );
        assert_eq!(status, GateStatus::Fail);
        assert_eq!(class, Some(GateFailureClass::TestFailure));
    }

    /// #168: the spawn error was the only account of why the gate produced no
    /// output, and the `Err` arm dropped it on the floor.
    ///
    /// Asserted against the log rather than the returned tuple, because the
    /// tuple was never the bug -- `Error` / `Environment` was already correct.
    /// What an operator got was a verdict with a cause that existed for one
    /// stack frame and was then discarded.
    /// A full disk is not a verdict on the diff, and a cargo gate is where it
    /// is most likely to be mistaken for one.
    ///
    /// The regression this pins: the log of a `cargo test` run whose *test*
    /// exhausted the volume carries no `target/` context, so the cargo-specific
    /// branch of the contention check ignored it and the run was classified
    /// `Fail` / `TestFailure`. A conclusive `Fail` is cached against the tree
    /// hash and replayed, so the tree stayed condemned until the row was
    /// deleted by hand.
    #[test]
    fn a_full_disk_is_contention_whatever_ran_into_it() {
        let tmp = tempfile::tempdir().unwrap();

        // The shape observed in the field: a test, not the build, hit the wall.
        let test_log = tmp.path().join("test.log");
        std::fs::write(
            &test_log,
            "running 6 tests\nredb: I/O error: No space left on device (os error 28)\n",
        )
        .unwrap();
        let (status, class, _) = classify_gate_result(
            "cargo test --workspace",
            &test_log,
            Ok(GateCommandOutcome {
                timed_out: false,
                exit_code: Some(101),
                resource_error: None,
                capture_error: None,
                first_output_ms: None,
                output_bytes: 0,
            }),
        );
        assert_eq!(status, GateStatus::Error, "a full disk is not a verdict");
        assert_eq!(class, Some(GateFailureClass::ResourceContention));
        // An Error is never replayed as a cached verdict, which is what keeps
        // the tree from staying condemned.
        assert_eq!(cached_failure_class(status), None);

        // Still a test failure when the log says nothing about storage.
        let clean_log = tmp.path().join("clean.log");
        std::fs::write(&clean_log, "assertion failed: left == right\n").unwrap();
        let (status, class, _) = classify_gate_result(
            "cargo test --workspace",
            &clean_log,
            Ok(GateCommandOutcome {
                timed_out: false,
                exit_code: Some(101),
                resource_error: None,
                capture_error: None,
                first_output_ms: None,
                output_bytes: 0,
            }),
        );
        assert_eq!(status, GateStatus::Fail);
        assert_eq!(class, Some(GateFailureClass::TestFailure));
    }

    #[test]
    fn a_gate_that_could_not_start_says_why_in_its_log() {
        let tmp = tempfile::tempdir().unwrap();
        let log_path = tmp.path().join("gate.log");
        // Created, so this test is only about the error surviving. Whether the
        // writer can create a missing log is the separate concern that
        // `a_headroom_refusal_reaches_a_log_that_does_not_exist_yet` owns.
        std::fs::write(&log_path, "").unwrap();

        let (status, class, exit) = classify_gate_result(
            "cargo test",
            &log_path,
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "sh: permission denied",
            )),
        );

        assert_eq!(status, GateStatus::Error);
        assert_eq!(class, Some(GateFailureClass::Environment));
        assert_eq!(exit, None);
        let log = std::fs::read_to_string(&log_path).expect("the diagnostic created the log");
        assert!(
            log.contains("sh: permission denied"),
            "the spawn error must survive into the log an operator reads: {log:?}"
        );
    }

    /// #167: the headroom refusal is raised *before* the log file is created,
    /// so an append-only write loses it a second time.
    ///
    /// This is the case that made the refusal unreachable in practice, and it
    /// is why the diagnostic writer creates rather than appends. The
    /// classification travels with it: a full disk is the same resource
    /// condition the running-gate arm reports, just caught early enough to
    /// refuse instead of letting cargo discover it as link failures.
    #[test]
    fn a_headroom_refusal_reaches_a_log_that_does_not_exist_yet() {
        let tmp = tempfile::tempdir().unwrap();
        let log_path = tmp.path().join("never-created.log");

        let (status, class, _) = classify_gate_result(
            "cargo test",
            &log_path,
            Err(std::io::Error::new(
                std::io::ErrorKind::StorageFull,
                "gate refusing to start: 1.4 GiB free, 8.0 GiB required",
            )),
        );

        assert_eq!(status, GateStatus::Error);
        assert_eq!(
            class,
            Some(GateFailureClass::ResourceContention),
            "a full disk is a host resource condition, not a property of the code"
        );
        let log = std::fs::read_to_string(&log_path)
            .expect("the refusal must create the log it is the only content of");
        assert!(log.contains("1.4 GiB free"), "{log:?}");
    }

    fn command_outcome(exit_code: Option<i32>, timed_out: bool) -> GateCommandOutcome {
        GateCommandOutcome {
            exit_code,
            timed_out,
            resource_error: None,
            capture_error: None,
            first_output_ms: None,
            output_bytes: 0,
        }
    }

    /// The timeout line names a scaled deadline's configured value only when
    /// scaling raised it, and says `unavailable` for a load it could not read.
    #[test]
    fn timeout_diagnostic_names_the_scaled_deadline_and_both_loads() {
        let environment = GateEnvironment {
            load_avg_1m_start: Some(15.0),
            load_avg_1m_end: None,
            cpu_count: Some(10),
            free_disk_bytes_start: None,
            free_disk_bytes_end: None,
        };
        let at_timeout = crate::gate_admission::LoadSample {
            load_1m: 40.0,
            cpus: 10,
        };
        assert_eq!(
            format_gate_timeout_diagnostic(Some(300), 450, &environment, Some(at_timeout)),
            "aethyme gate timeout exceeded after 450s (configured 300s, scaled from start load); \
             host load at start: load 1m 15.0/10 cpus = 1.50 per cpu; \
             host load at timeout: load 1m 40.0/10 cpus = 4.00 per cpu\n"
        );

        let unmeasured = GateEnvironment {
            load_avg_1m_start: None,
            ..environment
        };
        assert_eq!(
            format_gate_timeout_diagnostic(Some(300), 300, &unmeasured, None),
            "aethyme gate timeout exceeded after 300s; host load at start: unavailable; \
             host load at timeout: unavailable\n"
        );
    }

    /// Only faults the broker observed itself may defer a submission: a gate
    /// that never started, a host resource error, the broker's own deadline,
    /// or running out of disk.
    #[test]
    fn faults_the_broker_observed_are_host_faults() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        std::fs::write(&log, "").unwrap();

        let never_started: Result<GateCommandOutcome, std::io::Error> = Err(std::io::Error::new(
            std::io::ErrorKind::StorageFull,
            "1.4 GiB free",
        ));
        assert!(observed_host_fault(&never_started, &log));
        assert!(observed_host_fault(&Ok(command_outcome(None, true)), &log));
        let mut resource = command_outcome(Some(1), false);
        resource.resource_error = Some("lease lost".into());
        assert!(observed_host_fault(&Ok(resource), &log));

        std::fs::write(&log, "error: No space left on device (os error 28)\n").unwrap();
        assert!(observed_host_fault(
            &Ok(command_outcome(Some(101), false)),
            &log
        ));
    }

    /// The command's log is the change's own test output, so text that merely
    /// looks like a host problem stays a verdict. Deferring it would ask the
    /// agent to resubmit unchanged code forever.
    #[test]
    fn host_looking_test_output_is_not_a_host_fault() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        for (output, code) in [
            ("assertion failed: request timed out after 5s\n", 1),
            ("./scripts/check.sh: command not found\n", 127),
            ("thread panicked: database is locked\n", 101),
            ("", 124),
        ] {
            std::fs::write(&log, output).unwrap();
            let status = Ok(command_outcome(Some(code), false));
            let (_, class, _) =
                classify_gate_result("sh -c test", &log, Ok(command_outcome(Some(code), false)));
            assert!(
                class.is_some(),
                "{output:?} still gets a class for advisories"
            );
            if code == 124 {
                assert_eq!(class, Some(GateFailureClass::Timeout));
            }
            assert!(
                !observed_host_fault(&status, &log),
                "{output:?} (exit {code}) is the change's output, not a host fault"
            );
        }
        // A clean pass is never a host fault.
        assert!(!observed_host_fault(
            &Ok(command_outcome(Some(0), false)),
            &log
        ));
    }

    #[test]
    fn test_output_timeout_text_does_not_mark_the_gate_as_timed_out() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        std::fs::write(
            &log,
            "✓ runProcess terminates timed out commands 72ms\nNo test suite found\n",
        )
        .unwrap();

        assert_eq!(
            classify_gate_result(
                "pnpm quality:test:changed",
                &log,
                Ok(command_outcome(Some(1), false)),
            ),
            (
                GateStatus::Fail,
                Some(GateFailureClass::TestFailure),
                Some(1)
            )
        );

        std::fs::write(&log, "").unwrap();
        assert_eq!(
            classify_gate_result(
                "pnpm quality:test:changed",
                &log,
                Ok(command_outcome(Some(1), true)),
            ),
            (GateStatus::Error, Some(GateFailureClass::Timeout), Some(1))
        );
    }

    /// The control: a gate that genuinely ran and failed must keep reporting a
    /// test failure, because that is the one verdict the tree-hash cache
    /// reuses. A fix for #167/#168 that reclassified real failures would make
    /// every gate re-run forever.
    #[test]
    fn a_gate_that_ran_and_failed_is_still_a_test_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let log_path = tmp.path().join("gate.log");
        std::fs::write(&log_path, "test result: FAILED. 1 failed\n").unwrap();

        let (status, class, exit) = classify_gate_result(
            "cargo test",
            &log_path,
            Ok(GateCommandOutcome {
                exit_code: Some(101),
                timed_out: false,
                resource_error: None,
                capture_error: None,
                first_output_ms: Some(12),
                output_bytes: 30,
            }),
        );

        assert_eq!(status, GateStatus::Fail);
        assert_eq!(class, Some(GateFailureClass::TestFailure));
        assert_eq!(exit, Some(101));
    }

    #[test]
    fn timeout_text_test_failures_keep_their_class_but_bypass_the_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let log_path = tmp.path().join("gate.log");
        std::fs::write(&log_path, "test result: FAILED. 1 failed\n").unwrap();
        let (status, failure_class, exit_code) = classify_gate_result(
            "cargo test",
            &log_path,
            Ok(command_outcome(Some(101), false)),
        );
        assert_eq!(status, GateStatus::Fail);
        assert_eq!(failure_class, Some(GateFailureClass::TestFailure));

        let gate = synthetic_gate("timeout-text", true, "cargo test");
        let tree_hash = "timeout-text-tree";
        let mut store = BrokerStore::open(&tmp.path().join("broker.db")).unwrap();
        let profile = crate::gate_profile::ExecutionProfile::fixture_complete();
        let cache_provenance = profile.provenance();
        store
            .record_gate_result_with_execution_profile(
                &NewGateResult {
                    gate_name: gate.name.clone(),
                    tree_hash: tree_hash.to_string(),
                    definition_hash: gate.definition_hash.clone(),
                    status,
                    failure_class,
                    exit_code,
                    duration_ms: Some(1),
                    wait_duration_ms: Some(0),
                    first_output_ms: Some(1),
                    output_bytes: Some(30),
                    log_path: Some(log_path.to_string_lossy().into_owned()),
                    session_id: None,
                },
                &crate::GateEnvironment::default(),
                Some(&cache_provenance),
            )
            .unwrap();
        let profile_digest = profile.digest().unwrap();
        assert!(
            store
                .cached_gate_result_for_execution_profile(
                    &gate.name,
                    tree_hash,
                    &gate.definition_hash,
                    profile_digest,
                )
                .unwrap()
                .is_some()
        );

        std::fs::write(&log_path, "Test timed out in 5000ms\n").unwrap();
        let (timeout_status, timeout_failure_class, timeout_exit_code) = classify_gate_result(
            "cargo test",
            &log_path,
            Ok(command_outcome(Some(101), false)),
        );
        assert_eq!(timeout_status, GateStatus::Fail);
        assert_eq!(timeout_failure_class, Some(GateFailureClass::TestFailure));
        let cache_bypass_reason = should_bypass_timeout_text_test_failure_cache(
            gate.cache,
            timeout_status,
            timeout_failure_class,
            &log_path,
        )
        .then_some(TIMEOUT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON);
        assert_eq!(
            cache_bypass_reason,
            Some(TIMEOUT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON)
        );
        store
            .record_gate_result_with_execution_profile_and_cache_bypass(
                &NewGateResult {
                    gate_name: gate.name.clone(),
                    tree_hash: tree_hash.to_string(),
                    definition_hash: gate.definition_hash.clone(),
                    status: timeout_status,
                    failure_class: timeout_failure_class,
                    exit_code: timeout_exit_code,
                    duration_ms: Some(1),
                    wait_duration_ms: Some(0),
                    first_output_ms: Some(1),
                    output_bytes: Some(28),
                    log_path: Some(log_path.to_string_lossy().into_owned()),
                    session_id: None,
                },
                &crate::GateEnvironment::default(),
                Some(&cache_provenance),
                cache_bypass_reason,
            )
            .unwrap();
        assert!(
            store
                .cached_gate_result_for_execution_profile(
                    &gate.name,
                    tree_hash,
                    &gate.definition_hash,
                    profile_digest,
                )
                .unwrap()
                .is_none()
        );
    }

    const FAILED_VITEST_WITH_ENVIRONMENT_TEXT: &str = " RUN  v4.1.11 /work/app\n\nstderr | a.test.ts\nEACCES: permission denied\n\n⎯⎯⎯ Failed Tests 1 ⎯⎯⎯\n\nAssertionError: expected 1 to be 2\n⎯⎯⎯[1/1]⎯\n\n Test Files  1 failed | 2 passed (3)\n      Tests  1 failed | 8 passed (9)\n   Start at  10:11:12\n   Duration  1.00s\n";

    fn classified(log: &Path, outcome: GateCommandOutcome) -> GateClassification {
        classify_gate_run("pnpm test", log, Ok(outcome))
    }

    #[test]
    fn completed_vitest_failure_outranks_environment_text_for_exit_1_only() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        std::fs::write(&log, FAILED_VITEST_WITH_ENVIRONMENT_TEXT).unwrap();
        let environment = Some(GateFailureClass::Environment);
        for (code, status, class, flagged) in [
            (
                Some(1),
                GateStatus::Fail,
                Some(GateFailureClass::TestFailure),
                true,
            ),
            (Some(2), GateStatus::Error, environment, false),
            (Some(125), GateStatus::Error, environment, false),
            (Some(126), GateStatus::Error, environment, false),
            (Some(127), GateStatus::Error, environment, false),
            (Some(130), GateStatus::Error, environment, false),
            (
                Some(124),
                GateStatus::Error,
                Some(GateFailureClass::Timeout),
                false,
            ),
            // Never a verdict from a run that exited zero or was killed.
            (Some(0), GateStatus::Pass, None, false),
            (None, GateStatus::Cancelled, None, false),
        ] {
            let actual = classified(&log, command_outcome(code, false));
            assert_eq!(
                (
                    actual.status,
                    actual.failure_class,
                    actual.exit_code,
                    actual.environment_text_test_failure,
                ),
                (status, class, code.map(i64::from), flagged),
                "exit {code:?}"
            );
        }
    }

    #[test]
    fn incomplete_vitest_summary_keeps_the_environment_class() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        for (from, to) in [
            ("(9)", "(10)"),
            ("1 failed | 8 passed (9)", "9 passed (9)"),
            ("   Duration  1.00s\n", ""),
            (
                "AssertionError: expected 1 to be 2",
                "sh: pg_ctl: command not found",
            ),
        ] {
            assert!(FAILED_VITEST_WITH_ENVIRONMENT_TEXT.contains(from));
            std::fs::write(&log, FAILED_VITEST_WITH_ENVIRONMENT_TEXT.replace(from, to)).unwrap();
            let actual = classified(&log, command_outcome(Some(1), false));
            assert_eq!(actual.status, GateStatus::Error, "{from:?}");
            assert_eq!(
                actual.failure_class,
                Some(GateFailureClass::Environment),
                "{from:?}"
            );
            assert!(!actual.environment_text_test_failure, "{from:?}");
        }
        // Without environment text it is an ordinary, unflagged test failure.
        std::fs::write(
            &log,
            FAILED_VITEST_WITH_ENVIRONMENT_TEXT.replace("permission denied", "refused"),
        )
        .unwrap();
        let actual = classified(&log, command_outcome(Some(1), false));
        assert_eq!(actual.failure_class, Some(GateFailureClass::TestFailure));
        assert!(!actual.environment_text_test_failure);
    }

    #[test]
    fn vitest_failure_never_overrides_explicit_infrastructure_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        for (kind, expected) in [
            ("timeout", GateFailureClass::Timeout),
            ("capture", GateFailureClass::Environment),
            ("resource", GateFailureClass::ResourceContention),
            ("storage", GateFailureClass::ResourceContention),
            ("database", GateFailureClass::ResourceContention),
        ] {
            let extra = match kind {
                "storage" => "No space left on device\n",
                "database" => "database is locked\n",
                _ => "",
            };
            std::fs::write(
                &log,
                format!("{extra}{FAILED_VITEST_WITH_ENVIRONMENT_TEXT}"),
            )
            .unwrap();
            let mut outcome = command_outcome(Some(1), kind == "timeout");
            if kind == "capture" {
                outcome.capture_error = Some("incomplete pipe".into());
            }
            if kind == "resource" {
                outcome.resource_error = Some("lease lost".into());
            }
            let actual = classified(&log, outcome);
            assert_eq!(actual.status, GateStatus::Error, "{kind}");
            assert_eq!(actual.failure_class, Some(expected), "{kind}");
            assert!(!actual.environment_text_test_failure, "{kind}");
        }
    }

    #[test]
    fn environment_text_has_its_own_bypass_that_reads_no_log() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        let reason = |environment_text, early, cache| {
            test_failure_cache_bypass_reason(
                environment_text,
                early,
                cache,
                GateStatus::Fail,
                Some(GateFailureClass::TestFailure),
                &log,
            )
        };
        assert!(!log.exists());
        for early in [false, true] {
            for cache in [false, true] {
                assert_eq!(
                    reason(true, early, cache),
                    Some(ENVIRONMENT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON)
                );
            }
        }
        std::fs::write(&log, "Test timed out in 5000ms\n").unwrap();
        assert_eq!(
            reason(true, false, true),
            Some(ENVIRONMENT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON)
        );
        assert_eq!(
            reason(false, false, true),
            Some(TIMEOUT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON)
        );
        assert_eq!(reason(false, true, true), None);
        assert_eq!(reason(false, false, false), None);
        std::fs::write(&log, "permission denied\n").unwrap();
        assert_eq!(reason(false, false, true), None);
    }

    /// The same failure without environment text is the control.
    #[cfg(unix)]
    #[test]
    fn a_reclassified_failure_is_counted_and_never_reused() {
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        // The gate's own logs must not change the tree between the two runs.
        std::fs::create_dir_all(checkout_root.join(".git/info")).unwrap();
        std::fs::write(checkout_root.join(".git/info/exclude"), ".aethyme/\n").unwrap();
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let profile = crate::gate_profile::ExecutionProfile::fixture_complete();
        struct Quiet {
            early: bool,
        }
        impl GateProgressSink for Quiet {
            fn early_verification_cancelled(&self) -> Option<bool> {
                self.early.then_some(false)
            }
            fn report(&self, _line: &str) {}
        }
        for (name, environment_text, cache, early) in [
            ("reclassified", true, true, false),
            ("reclassified-uncached", true, false, false),
            ("reclassified-early", true, true, true),
            ("ordinary", false, true, false),
        ] {
            let output = if environment_text {
                FAILED_VITEST_WITH_ENVIRONMENT_TEXT.to_string()
            } else {
                FAILED_VITEST_WITH_ENVIRONMENT_TEXT.replace("permission denied", "refused")
            };
            let source = root.path().join(format!("{name}.txt"));
            std::fs::write(&source, output).unwrap();
            let mut store = BrokerStore::open(&root.path().join(format!("{name}.db"))).unwrap();
            let gate = synthetic_gate(name, cache, &format!("cat '{}'; exit 1", source.display()));
            let recorder = crate::phase_telemetry::Recorder::default();
            let mut run = || {
                let _installed = crate::phase_telemetry::install(recorder.clone());
                run_selections_with_profile_capture(
                    &mut store,
                    &checkout_root,
                    &checkout,
                    vec![Selection {
                        gate: &gate,
                        triggered_by: None,
                        owner_paths: Vec::new(),
                    }],
                    None,
                    CachePolicy::Use,
                    GateRuntimeContext {
                        fresh_checkout: false,
                        slot_handoff: None,
                        progress: &Quiet { early },
                        admission_host: &SequencedAdmissionHost::new(vec![None]),
                        deadline: None,
                        comparison_base: None,
                        storage: GateStorageLocations::default(),
                    },
                    |_, _| None,
                    |_, _, _, _| None,
                    |_, _| profile.clone(),
                )
                .unwrap()
                .remove(0)
            };
            let first = run();
            let second = run();
            assert_eq!(first.status, GateStatus::Fail, "{name}");
            assert_eq!(
                first.failure_class,
                Some(GateFailureClass::TestFailure),
                "{name}"
            );
            assert!(!first.is_host_fault(), "{name} is rejected, not deferred");
            assert_eq!(
                first.environment_text_test_failure, environment_text,
                "{name}"
            );
            // Serialized only when true.
            assert_eq!(
                serde_json::to_value(&first)
                    .unwrap()
                    .get("environment_text_test_failure")
                    .is_some(),
                environment_text,
                "{name}"
            );
            assert_eq!(second.status, GateStatus::Fail, "{name}");
            assert_eq!(second.cached, !environment_text, "{name}");
            let expected = environment_text.then_some(2);
            let (_, counts) = recorder.totals();
            for counter in [
                "gate_environment_text_test_failure",
                "gate_vitest_summary_parse",
            ] {
                assert_eq!(counts.get(counter).copied(), expected, "{name}: {counts:?}");
            }
            // Every stored row is cleared with the reason, or none is.
            let database =
                rusqlite::Connection::open(root.path().join(format!("{name}.db"))).unwrap();
            let cleared: Vec<Option<String>> = database
                .prepare("SELECT cleared_reason FROM gate_results ORDER BY id")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            let reason = environment_text
                .then(|| ENVIRONMENT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON.to_string());
            assert!(!cleared.is_empty(), "{name}");
            assert!(cleared.iter().all(|stored| *stored == reason), "{name}");
            // Every store lookup, whatever identity it binds.
            assert_eq!(
                store
                    .cached_gate_result(&gate.name, &first.tree_hash)
                    .unwrap()
                    .is_some(),
                !environment_text,
                "{name}"
            );
            assert_eq!(
                store
                    .cached_gate_result_for_definition(
                        &gate.name,
                        &first.tree_hash,
                        &gate.definition_hash,
                    )
                    .unwrap()
                    .is_some(),
                !environment_text,
                "{name}"
            );
        }
    }

    /// An early verification cancelled between the command's exit and its
    /// classification stays cancelled, whatever the log says.
    #[cfg(unix)]
    #[test]
    fn cancellation_outranks_a_completed_vitest_failure() {
        /// Cancelled once the process named in the file has been reaped.
        struct CancelledAfterExit(PathBuf);
        impl GateProgressSink for CancelledAfterExit {
            fn early_verification_cancelled(&self) -> Option<bool> {
                let pid = std::fs::read_to_string(&self.0)
                    .ok()
                    .and_then(|text| text.trim().parse::<i32>().ok());
                // SAFETY: signal zero only probes the process.
                Some(pid.is_some_and(|pid| unsafe { libc::kill(pid, 0) } != 0))
            }
            fn report(&self, _line: &str) {}
        }
        let root = tempfile::tempdir().unwrap();
        let checkout_root = root.path().join("checkout");
        init_repo(&checkout_root);
        let checkout = GitRepo::discover(&checkout_root).unwrap();
        let mut store = BrokerStore::open(&root.path().join("broker.db")).unwrap();
        let source = root.path().join("output.txt");
        std::fs::write(&source, FAILED_VITEST_WITH_ENVIRONMENT_TEXT).unwrap();
        let pid = root.path().join("pid");
        let gate = synthetic_gate(
            "cancelled",
            true,
            &format!(
                "echo $$ > '{}'; cat '{}'; exit 1",
                pid.display(),
                source.display()
            ),
        );
        let profile = crate::gate_profile::ExecutionProfile::fixture_complete();
        let outcomes = run_selections_with_profile_capture(
            &mut store,
            &checkout_root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Use,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: None,
                progress: &CancelledAfterExit(pid),
                admission_host: &SequencedAdmissionHost::new(vec![None]),
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::default(),
            },
            |_, _| None,
            |_, _, _, _| None,
            |_, _| profile.clone(),
        )
        .unwrap();
        assert_eq!(outcomes[0].exit_code, Some(1), "the command finished");
        assert_eq!(outcomes[0].status, GateStatus::Cancelled);
        assert_eq!(outcomes[0].failure_class, None);
        assert!(!outcomes[0].environment_text_test_failure);
    }

    const FAILED_TAP: &str = "TAP version 13\n# Subtest: computes a value\nnot ok 1 - computes a value\n  ---\n  error: assertion failed\n  ...\n1..1\n# tests 1\n# pass 0\n# fail 1\n# cancelled 0\n# skipped 0\n# todo 0\n";

    #[test]
    fn completed_tap_failure_disambiguates_exit_126_only() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        std::fs::write(&log, FAILED_TAP).unwrap();
        for (code, status, class) in [
            (126, GateStatus::Fail, GateFailureClass::TestFailure),
            (127, GateStatus::Error, GateFailureClass::Environment),
        ] {
            assert_eq!(
                classify_gate_result("node --test", &log, Ok(command_outcome(Some(code), false))),
                (status, Some(class), Some(i64::from(code)))
            );
        }
    }

    #[test]
    fn tap_failure_never_overrides_explicit_infrastructure_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        std::fs::write(&log, FAILED_TAP).unwrap();
        for kind in ["timeout", "capture", "resource"] {
            let mut outcome = command_outcome(Some(126), kind == "timeout");
            if kind == "capture" {
                outcome.capture_error = Some("incomplete pipe".into());
            }
            if kind == "resource" {
                outcome.resource_error = Some("lease lost".into());
            }
            let (status, class, _) = classify_gate_result("node --test", &log, Ok(outcome));
            assert_eq!(status, GateStatus::Error, "{kind}");
            assert_ne!(class, Some(GateFailureClass::TestFailure), "{kind}");
        }
    }

    #[test]
    fn tap_failure_preserves_environment_diagnostics() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        for diagnostic in [
            "command not found",
            "not found on PATH",
            "executable file not found",
            "Permission denied",
            "cannot execute",
        ] {
            std::fs::write(&log, format!("{FAILED_TAP}# {diagnostic}\n")).unwrap();
            assert_eq!(
                classify_gate_result("node --test", &log, Ok(command_outcome(Some(126), false))),
                (
                    GateStatus::Error,
                    Some(GateFailureClass::Environment),
                    Some(126)
                ),
                "{diagnostic}"
            );
        }
    }

    #[test]
    fn tap_failure_requires_complete_consistent_report() {
        assert!(tap_failure_report(FAILED_TAP));
        assert!(tap_failure_report(&format!(
            "{FAILED_TAP}# duration_ms 1.5\n"
        )));
        for counter in [
            "tests 1",
            "pass 0",
            "fail 1",
            "cancelled 0",
            "skipped 0",
            "todo 0",
        ] {
            assert!(
                !tap_failure_report(&FAILED_TAP.replace(&format!("# {counter}\n"), "")),
                "omitted {counter}"
            );
        }
        for malformed in [
            format!("unrelated prefix\n{FAILED_TAP}"),
            format!("{FAILED_TAP}unrelated suffix\n"),
            format!("{FAILED_TAP}# unrelated suffix\n"),
            format!("{FAILED_TAP}# duration_ms NaN\n"),
            format!("{FAILED_TAP}# duration_ms 1\n# duration_ms 1\n"),
            format!("{FAILED_TAP}  indented suffix\n"),
            FAILED_TAP.replace("1..1", "1..1 garbage"),
            FAILED_TAP.replace("TAP version 13\n", ""),
            FAILED_TAP.replace("1..1\n", ""),
            FAILED_TAP.replace("1..1\n", "1..1\n1..1\n"),
            FAILED_TAP.replace("not ok 1", "not ok 2"),
            FAILED_TAP.replace("# fail 1", "# fail 2"),
            FAILED_TAP.replace("# pass 0", "# pass 0\n# pass 0"),
            FAILED_TAP.replace("# tests 1", "# tests 2"),
            FAILED_TAP.replace("# fail 1", "# fail 18446744073709551615"),
            FAILED_TAP.replace("not ok 1", "ok 1"),
            FAILED_TAP.replace("computes a value\n  ---", "computes a value # TODO\n  ---"),
            format!("{FAILED_TAP}Bail out! broken transport\n"),
        ] {
            assert!(!tap_failure_report(&malformed), "accepted {malformed:?}");
        }
    }

    #[test]
    fn successful_or_incomplete_tap_does_not_reclassify_exit_126() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("gate.log");
        for output in [
            "TAP version 13\nok 1 - pass\n1..1\n# tests 1\n# pass 1\n# fail 0\n",
            "TAP version 13\nnot ok 1 - assertion\n",
            "sh: ./check: Permission denied\n",
        ] {
            std::fs::write(&log, output).unwrap();
            assert_eq!(
                classify_gate_result("node --test", &log, Ok(command_outcome(Some(126), false))),
                (
                    GateStatus::Error,
                    Some(GateFailureClass::Environment),
                    Some(126)
                )
            );
        }
    }

    #[test]
    fn incomplete_pipe_capture_is_nonconclusive() {
        let tmp = tempfile::tempdir().unwrap();
        let log_path = tmp.path().join("gate.log");
        std::fs::write(&log_path, "gate command finished\n").unwrap();
        let command = Ok(GateCommandOutcome {
            exit_code: Some(0),
            timed_out: false,
            resource_error: None,
            capture_error: Some("gate output capture incomplete: pipe remained open".to_string()),
            first_output_ms: Some(1),
            output_bytes: 42,
        });
        assert!(observed_host_fault(&command, &log_path));
        let (status, class, exit) = classify_gate_result("sh -c gate", &log_path, command);
        assert_eq!(status, GateStatus::Error);
        assert_eq!(class, Some(GateFailureClass::Environment));
        assert_eq!(exit, Some(0));
        assert_eq!(cached_failure_class(status), None);
    }

    #[test]
    fn config_parses_sorts_cheap_first_and_rejects_bad_globs() {
        let tmp = tempfile::tempdir().unwrap();
        write_config(
            tmp.path(),
            r#"
[[gate]]
name = "pytest"
command = "pytest -q"
cost = 2
triggers = ["**/*.py"]
resource_ttl_seconds = 60
resource_wait_seconds = 15
timeout_seconds = 30

[gate.managed_cache]
key = "python-env"
max_bytes = 1048576

[[gate.resources]]
key = "database_port"
kind = "tcp_port"
start = 55000
end = 55999

[[gate]]
name = "lint"
command = "ruff check ."
cost = 1
triggers = ["**/*.py"]

[[gate]]
name = "always"
command = "true"
"#,
        );
        let gates = load_gates(tmp.path()).unwrap();
        assert_eq!(
            gates.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(),
            vec!["always", "lint", "pytest"]
        );
        let pytest = gates.iter().find(|gate| gate.name == "pytest").unwrap();
        assert_eq!(pytest.resource_ttl_seconds, 60);
        assert_eq!(pytest.resource_wait_seconds, 15);
        assert_eq!(pytest.timeout_seconds, Some(30));
        assert_eq!(
            pytest.managed_cache,
            Some(ManagedGateCache {
                key: "python-env".into(),
                max_bytes: 1_048_576,
            })
        );
        assert_eq!(pytest.resources.len(), 1);
        assert!(matches!(
            pytest.resources[0].resource,
            crate::HostResourceKind::TcpPort {
                start: 55000,
                end: 55999
            }
        ));
        assert_eq!(pytest.definition_hash.len(), 64);

        write_config(
            tmp.path(),
            "[[gate]]\nname = \"bad\"\ncommand = \"x\"\ntriggers = [\"[\"]\n",
        );
        assert!(matches!(
            load_gates(tmp.path()),
            Err(GateConfigError::BadGlob { .. })
        ));

        write_config(
            tmp.path(),
            "[[gate]]\nname='bad-resource'\ncommand='x'\nresource_ttl_seconds=1\n\
             [[gate.resources]]\nkey='slot'\nkind='capacity'\npool='test'\nunits=1\nlimit=1\n",
        );
        assert!(matches!(
            load_gates(tmp.path()),
            Err(GateConfigError::BadResources { .. })
        ));

        for timeout in ["0", "-1", "'soon'"] {
            write_config(
                tmp.path(),
                &format!("[[gate]]\nname='bad-timeout'\ncommand='x'\ntimeout_seconds={timeout}\n"),
            );
            assert!(matches!(
                load_gates(tmp.path()),
                Err(GateConfigError::BadTimeout { .. })
            ));
        }
    }

    #[test]
    fn scope_manifest_is_deterministic_redacted_and_command_drift_bound() {
        let first = parse_gates(
            r#"
[[gate]]
name = "backend"
command = "SECRET_TOKEN=hidden /private/operator/run-tests"
cost = 3
triggers = ["backend/**", "Cargo.toml"]
cache = false
timeout_seconds = 300

[[gate.resources]]
key = "database_port"
kind = "tcp_port"
start = 55000
end = 55999
"#,
        )
        .unwrap();
        let first_manifest = gate_scope_manifest(&first);
        let repeated = gate_scope_manifest(&first);
        assert_eq!(first_manifest, repeated);
        verify_gate_scope_manifest(&first_manifest).unwrap();
        assert_eq!(
            first_manifest.schema_version,
            GATE_SCOPE_MANIFEST_SCHEMA_VERSION
        );
        assert!(!first_manifest.semantic_advice.enforced);
        assert_eq!(first_manifest.gates[0].name, "backend");
        assert_eq!(first_manifest.gates[0].triggers[0], "backend/**");
        assert_eq!(first_manifest.gates[0].timeout_seconds, Some(300));

        let encoded = serde_json::to_string(&first_manifest).unwrap();
        assert!(!encoded.contains("SECRET_TOKEN"), "{encoded}");
        assert!(!encoded.contains("/private/operator"), "{encoded}");
        assert!(!encoded.contains("run-tests"), "{encoded}");

        let second = parse_gates(
            r#"
[[gate]]
name = "backend"
command = "different-command"
cost = 3
triggers = ["backend/**", "Cargo.toml"]
cache = false
timeout_seconds = 301

[[gate.resources]]
key = "database_port"
kind = "tcp_port"
start = 55000
end = 55999
"#,
        )
        .unwrap();
        assert_ne!(
            first_manifest.manifest_sha256,
            gate_scope_manifest(&second).manifest_sha256
        );

        let mut newer = first_manifest.clone();
        newer.schema_version += 1;
        assert!(matches!(
            verify_gate_scope_manifest(&newer),
            Err(GateScopeError::UnsupportedManifestSchema { .. })
        ));
        let mut corrupted = first_manifest.clone();
        corrupted.gates[0].triggers.push("other/**".into());
        assert!(matches!(
            verify_gate_scope_manifest(&corrupted),
            Err(GateScopeError::ManifestDigestMismatch)
        ));
        let mut unknown = serde_json::to_value(&first_manifest).unwrap();
        unknown["unexpected"] = serde_json::json!(true);
        assert!(serde_json::from_value::<GateScopeManifest>(unknown).is_err());
    }

    #[test]
    fn source_refresh_advances_tree_files_and_never_leaves_the_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let checkout = tmp.path().join("checkout");
        let outside = tmp.path().join("outside.rs");
        std::fs::create_dir_all(checkout.join("src")).unwrap();
        std::fs::write(checkout.join("src/lib.rs"), "pub fn a() {}\n").unwrap();
        std::fs::write(&outside, "fn outside() {}\n").unwrap();
        std::os::unix::fs::symlink(&outside, checkout.join("linked.rs")).unwrap();
        let past = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        for path in [checkout.join("src/lib.rs"), outside.clone()] {
            std::fs::File::open(&path)
                .unwrap()
                .set_modified(past)
                .unwrap();
        }
        let now = UNIX_EPOCH + Duration::from_secs(2_000_000_000);

        let refreshed = refresh_source_mtimes(
            &checkout,
            &[
                "src/lib.rs".into(),
                "linked.rs".into(),
                "deleted-in-worktree.rs".into(),
            ],
            now,
        )
        .unwrap();

        assert_eq!(refreshed, 1);
        let modified = |path: &Path| std::fs::metadata(path).unwrap().modified().unwrap();
        assert_eq!(modified(&checkout.join("src/lib.rs")), now);
        assert_eq!(
            modified(&outside),
            past,
            "a symlinked source must not reach outside the tree under test"
        );
        assert_eq!(
            std::fs::read_to_string(checkout.join("src/lib.rs")).unwrap(),
            "pub fn a() {}\n"
        );
    }

    /// Over its ceiling, a cargo target first loses the build units a newer
    /// generation superseded; it is rotated only when that is not enough, so
    /// the next build keeps the units it uses.
    #[test]
    fn managed_cache_over_its_ceiling_prunes_superseded_units_before_rotating() {
        for deferred_deletion in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let host_state = tmp.path().join("state");
            let directory = tmp.path().join("gates/repository/cargo");
            let profile = directory.join("debug");
            write_unit_generations(&profile);
            let policy = ManagedGateCache {
                key: "cargo".into(),
                max_bytes: 1_000,
            };

            let runtime = prepare_managed_gate_cache_in(
                Some(&policy),
                "repository",
                &StderrGateProgressSink,
                "test",
                tmp.path(),
                deferred_deletion.then_some(host_state.as_path()),
            )
            .unwrap()
            .unwrap();

            assert_eq!(runtime.provenance.bytes_before, 1_202);
            assert!(!runtime.provenance.rotated_before_run);
            assert!(!profile.join("deps/libwork-aaaaaaaaaaaaaaaa.rlib").exists());
            assert!(profile.join("deps/libwork-bbbbbbbbbbbbbbbb.rlib").exists());
            assert!(
                profile
                    .join(".fingerprint/work-bbbbbbbbbbbbbbbb/lib-work")
                    .exists()
            );
            // Staged in the host cache root for the storage worker, or
            // deleted inline when that worker is off.
            let staging: Vec<_> = std::fs::read_dir(tmp.path())
                .unwrap()
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with(".aethyme-storage-evicting-"))
                .collect();
            // A deferred prune also records its size beside the staging
            // directory, for `broker status` and the worker.
            assert_eq!(
                staging.len(),
                2 * usize::from(deferred_deletion),
                "{staging:?}"
            );
            if deferred_deletion {
                let staged = crate::storage_ledger::check::staged_deletions(tmp.path());
                assert_eq!(staged.len(), 1, "{staged:?}");
                assert_eq!(staged[0].bytes, Some(601), "{staged:?}");
            }
            assert_eq!(
                std::fs::read_to_string(directory.join(PRUNED_UNITS_MARKER)).unwrap(),
                "debug/.fingerprint/work-aaaaaaaaaaaaaaaa"
            );
        }
    }

    fn write_unit_generations(profile: &Path) {
        let base = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let write = |path: &Path, bytes: usize, seconds: u64| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, vec![0_u8; bytes]).unwrap();
            let when = base + Duration::from_secs(seconds);
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_times(
                    std::fs::FileTimes::new()
                        .set_modified(when)
                        .set_accessed(when),
                )
                .unwrap();
        };
        for (hash, seconds) in [("aaaaaaaaaaaaaaaa", 10), ("bbbbbbbbbbbbbbbb", 100)] {
            write(
                &profile.join(format!(".fingerprint/work-{hash}/lib-work")),
                1,
                seconds,
            );
            write(
                &profile.join(format!("deps/libwork-{hash}.rlib")),
                600,
                seconds,
            );
        }
    }

    /// A gate counts, after its build, the units cargo rebuilt with a pruned
    /// hash, so a misjudged access time shows up in the metrics.
    #[test]
    fn the_build_after_a_prune_counts_units_rebuilt_with_a_pruned_hash() {
        let tmp = tempfile::tempdir().unwrap();
        let directory = tmp.path().join("gates/repository/cargo");
        let profile = directory.join("debug");
        write_unit_generations(&profile);
        let policy = ManagedGateCache {
            key: "cargo".into(),
            max_bytes: 1_000,
        };
        prepare_managed_gate_cache_in(
            Some(&policy),
            "repository",
            &StderrGateProgressSink,
            "test",
            tmp.path(),
            None,
        )
        .unwrap()
        .unwrap();
        // This gate's build rebuilds the pruned generation.
        std::fs::create_dir_all(profile.join(".fingerprint/work-aaaaaaaaaaaaaaaa")).unwrap();

        let recorder = crate::phase_telemetry::Recorder::default();
        let rebuilt = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            count_units_rebuilt_after_prune(&directory)
        };

        assert_eq!(rebuilt, Some(1));
        let (_, counts) = recorder.totals();
        assert_eq!(
            counts.get("managed_cache_prune_rebuilt_unit"),
            Some(&1),
            "{counts:?}"
        );
        assert_eq!(
            recorder.attachments()["managed_cache_prune"]["rebuilt_after_previous_prune"],
            1
        );
        assert!(!directory.join(PRUNED_UNITS_MARKER).exists());
        assert_eq!(count_units_rebuilt_after_prune(&directory), None);
    }

    /// Finding (a) of #2041: a prune the storage worker recorded between
    /// gates survives the next gate's preparation (nothing was built since
    /// it), and that gate's build is what gets counted.
    #[test]
    fn a_worker_prune_record_is_counted_after_the_next_build_not_before_it() {
        let tmp = tempfile::tempdir().unwrap();
        let directory = tmp.path().join("gates/repository/cargo");
        let profile = directory.join("debug");
        write_unit_generations(&profile);
        let policy = ManagedGateCache {
            key: "cargo".into(),
            max_bytes: u64::MAX,
        };
        // What the worker staged (it renamed the unit away).
        std::fs::remove_dir_all(profile.join(".fingerprint/work-aaaaaaaaaaaaaaaa")).unwrap();
        append_pruned_units(
            &directory,
            &["debug/.fingerprint/work-aaaaaaaaaaaaaaaa".into()],
        );
        prepare_managed_gate_cache_in(
            Some(&policy),
            "repository",
            &StderrGateProgressSink,
            "test",
            tmp.path(),
            None,
        )
        .unwrap()
        .unwrap();
        assert!(
            directory.join(PRUNED_UNITS_MARKER).exists(),
            "the record waits for a build"
        );
        // The gate's build rebuilds it.
        std::fs::create_dir_all(profile.join(".fingerprint/work-aaaaaaaaaaaaaaaa")).unwrap();
        assert_eq!(count_units_rebuilt_after_prune(&directory), Some(1));
        // A later prune adds to a record no build has counted yet.
        append_pruned_units(
            &directory,
            &["debug/.fingerprint/a-1111111111111111".into()],
        );
        append_pruned_units(
            &directory,
            &["debug/.fingerprint/b-2222222222222222".into()],
        );
        assert_eq!(
            std::fs::read_to_string(directory.join(PRUNED_UNITS_MARKER)).unwrap(),
            "debug/.fingerprint/a-1111111111111111\ndebug/.fingerprint/b-2222222222222222"
        );
    }

    #[test]
    fn missing_managed_cache_is_measured_as_empty_before_creation() {
        let tmp = tempfile::tempdir().unwrap();
        let policy = ManagedGateCache {
            key: "cargo".into(),
            max_bytes: 3,
        };
        let directory = tmp.path().join("gates/repository/cargo");
        assert!(!directory.exists());

        let runtime = prepare_managed_gate_cache_in(
            Some(&policy),
            "repository",
            &StderrGateProgressSink,
            "test",
            tmp.path(),
            None,
        )
        .unwrap()
        .unwrap();

        assert_eq!(runtime.provenance.bytes_before, 0);
        assert_eq!(runtime.provenance.inodes_before, 0);
        assert!(!runtime.provenance.rotated_before_run);
        assert!(runtime.directory.is_dir());
    }

    #[test]
    fn managed_cache_rotates_only_its_broker_owned_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let policy = ManagedGateCache {
            key: "cargo".into(),
            max_bytes: 3,
        };
        let directory = tmp.path().join("gates/repository/cargo");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("large"), b"1234").unwrap();

        let runtime = prepare_managed_gate_cache_in(
            Some(&policy),
            "repository",
            &StderrGateProgressSink,
            "test",
            tmp.path(),
            None,
        )
        .unwrap()
        .unwrap();

        assert!(runtime.provenance.rotated_before_run);
        assert_eq!(runtime.provenance.bytes_before, 4);
        assert!(runtime.directory.is_dir());
        assert!(!runtime.directory.join("large").exists());
        assert_eq!(
            std::fs::read_dir(tmp.path().join("gates/repository"))
                .unwrap()
                .count(),
            1
        );
    }

    #[test]
    fn explicit_only_gates_are_available_but_never_automatically_selected() {
        let gates = parse_gates(
            r#"
            [[gate]]
            name = "light"
            command = "true"
            triggers = ["**"]
            [[gate]]
            name = "build"
            command = "true"
            explicit_only = true
        "#,
        )
        .unwrap();
        let selected = select_gates(&gates, &["src/main.rs".into()]);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].gate.name, "light");
        let manifest = gate_scope_manifest(&gates);
        assert!(
            manifest
                .gates
                .iter()
                .find(|gate| gate.name == "build")
                .unwrap()
                .explicit_only
        );
        verify_gate_scope_manifest(&manifest).unwrap();
        assert!(
            parse_gates("[[gate]]\nname = 'bad'\ncommand = 'true'\nexplicit_only = 'yes'\n")
                .is_err()
        );
    }

    #[test]
    fn selection_matrix_docs_only_diff_runs_no_test_gates() {
        let tmp = tempfile::tempdir().unwrap();
        write_config(
            tmp.path(),
            r#"
[[gate]]
name = "pytest"
command = "pytest -q"
triggers = ["**/*.py", "pyproject.toml"]

[[gate]]
name = "cargo"
command = "cargo test"
triggers = ["**/*.rs", "**/Cargo.toml"]
"#,
        );
        let gates = load_gates(tmp.path()).unwrap();

        // Docs-only diff → zero gates.
        assert!(select_gates(&gates, &["docs/guide.md".into()]).is_empty());

        // Python diff → pytest only, and --why knows which file.
        let selections = select_gates(
            &gates,
            &[
                "src/auth.py".into(),
                "tests/test_auth.py".into(),
                "README.md".into(),
            ],
        );
        assert_eq!(selections.len(), 1);
        assert_eq!(selections[0].gate.name, "pytest");
        assert_eq!(selections[0].triggered_by.as_deref(), Some("src/auth.py"));
        assert_eq!(
            selections[0].owner_paths,
            vec!["src/auth.py".to_string(), "tests/test_auth.py".to_string()]
        );

        // Nested Cargo.toml matches the rooted-glob form.
        let selections = select_gates(&gates, &["crates/x/Cargo.toml".into()]);
        assert_eq!(selections.len(), 1);
        assert_eq!(selections[0].gate.name, "cargo");
    }

    /// One verification slot, one long build holding the shared cache, two
    /// submits. The first needs that cache and must wait for it; the second
    /// needs no host resource at all. The first gives its slot back while it
    /// waits, so the second verifies at once instead of queueing behind a wait
    /// it has no part in. Before the handoff the first held the slot for its
    /// whole resource wait (here 120 s), and the second's 20 s attempt to get
    /// a slot failed.
    #[test]
    fn a_submit_waiting_for_a_held_cache_lease_leaves_its_slot_to_one_needing_none() {
        const NAMESPACE: &str = "handoff-merge-sim";
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repo");
        init_repo(&root);
        let commit = GitRepo::discover(&root).unwrap().head_commit().unwrap();
        let resource_db = owner.path().join("host-state/resources.db");
        let storage = GateStorageLocations::Captured {
            host_resource_db_path: Some(resource_db.clone()),
            host_cache_dir: Some(owner.path().join("cache")),
        };

        let (materialized, cache_owner) = std::sync::mpsc::channel();
        let (build_holds_cache, held) = std::sync::mpsc::channel::<()>();
        let waiter = std::thread::spawn({
            let root = root.clone();
            let commit = commit.clone();
            let database = owner.path().join("waiter.db");
            let storage = storage.clone();
            move || {
                let root_plan = crate::verification::default_worktree_root_plan(&root);
                let mut slot =
                    crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
                        &root,
                        NAMESPACE,
                        1,
                        &root_plan,
                        Duration::from_secs(1),
                        &mut |_, _| false,
                    )
                    .unwrap();
                let checkout = slot
                    .as_mut()
                    .unwrap()
                    .materialize(&GitRepo::discover(&root).unwrap(), &commit)
                    .unwrap();
                // The cache is keyed by the repository the gate resolves from
                // its own checkout; the build holds exactly that key.
                materialized
                    .send(git_origin_fingerprint(&checkout))
                    .unwrap();
                held.recv().unwrap();
                let mut gate = synthetic_gate("cached-build", false, "touch .built");
                gate.managed_cache = Some(ManagedGateCache {
                    key: "shared-build".into(),
                    max_bytes: 1024 * 1024,
                });
                gate.resource_wait_seconds = 120;
                let mut store = BrokerStore::open(&database).unwrap();
                let progress = Lines::default();
                let host = SequencedAdmissionHost::new(vec![None]);
                let handoff = crate::verification::PooledSlotHandoff::new(
                    &mut slot, &root, NAMESPACE, 1, &root_plan, &commit, None,
                );
                let outcomes = run_selections_with_admission(
                    &mut store,
                    &root,
                    &checkout,
                    vec![Selection {
                        gate: &gate,
                        triggered_by: None,
                        owner_paths: Vec::new(),
                    }],
                    None,
                    CachePolicy::Bypass,
                    GateRuntimeContext {
                        fresh_checkout: true,
                        progress: &progress,
                        admission_host: &host,
                        deadline: None,
                        comparison_base: None,
                        storage,
                        slot_handoff: Some(&handoff),
                    },
                    |_, _| None,
                    |_, _, _, _| None,
                );
                let counts = handoff.counts();
                let held_at_the_end = slot.is_some();
                let lines = progress.0.into_inner().unwrap();
                (outcomes, counts, held_at_the_end, lines)
            }
        });

        // The long build: it holds the managed cache the first submit needs.
        let repository = cache_owner
            .recv_timeout(Duration::from_secs(60))
            .expect("the first submit took its slot");
        let mut coordinator = crate::HostResourceCoordinator::open(&resource_db).unwrap();
        let build = coordinator
            .acquire(&crate::HostResourceRequest {
                schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
                request_id: "long-build".into(),
                repository: repository.clone(),
                worktree_fingerprint: "long-build".into(),
                run_id: "long-build".into(),
                ttl_seconds: 300,
                holder_pid: Some(std::process::id()),
                resources: vec![crate::HostResourceRequirement {
                    key: "managed_cache".into(),
                    resource: crate::HostResourceKind::ExclusiveKey {
                        name: managed_cache_lease_name(&repository, "shared-build"),
                    },
                }],
            })
            .unwrap();
        build_holds_cache.send(()).unwrap();

        // The second submit: no host resource, only a slot.
        let root_plan = crate::verification::default_worktree_root_plan(&root);
        let mut slot = crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
            &root,
            NAMESPACE,
            1,
            &root_plan,
            Duration::from_secs(1),
            &mut |waited, _| waited >= Duration::from_secs(20),
        )
        .unwrap()
        .expect("a submit waiting for a cache lease kept the only verification slot");
        let checkout = slot
            .materialize(&GitRepo::discover(&root).unwrap(), &commit)
            .unwrap();
        let gate = synthetic_gate("plain-check", false, "true");
        let mut store = BrokerStore::open(&owner.path().join("second.db")).unwrap();
        let progress = Lines::default();
        let host = SequencedAdmissionHost::new(vec![None]);
        let outcomes = run_selections_with_admission(
            &mut store,
            &root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Bypass,
            GateRuntimeContext {
                fresh_checkout: true,
                progress: &progress,
                admission_host: &host,
                deadline: None,
                comparison_base: None,
                storage: storage.clone(),
                slot_handoff: None,
            },
            |_, _| None,
            |_, _, _, _| None,
        )
        .unwrap();
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Pass);
        if waiter.is_finished() {
            let (outcomes, counts, _, lines) = waiter.join().unwrap();
            let build_lease = coordinator.renew(
                &build.lease.lease_id,
                build.lease.generation,
                &build.ownership_token,
                300,
            );
            panic!(
                "the first submit stopped waiting for the cache the build holds: \
                 {outcomes:?}, handoffs {counts:?}, progress {lines:#?}, \
                 build lease now {build_lease:?}"
            );
        }
        drop(slot);

        // The build finishes; the first submit takes the cache, a slot, and runs.
        coordinator
            .release(
                &build.lease.lease_id,
                build.lease.generation,
                &build.ownership_token,
            )
            .unwrap();
        let (outcomes, counts, held_at_the_end, lines) = waiter.join().unwrap();
        let outcomes = outcomes.unwrap_or_else(|error| panic!("{error}: {lines:#?}"));
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Pass, "{outcomes:?}");
        assert!(outcomes[0].resource_lease.is_some());
        assert_eq!(counts, (1, 1), "one release and one re-acquire");
        assert!(
            lines
                .iter()
                .any(|line| line.contains("cached-build must wait (resources)")),
            "the held cache, not load or owner locks, released the slot: {lines:#?}"
        );
        assert!(
            held_at_the_end,
            "the slot taken again is the caller's to clean up"
        );
    }

    /// Gives its slot back like the pooled handoff, but re-acquires a checkout
    /// of another commit: the gate must refuse it rather than run a tree it
    /// never judged.
    struct WrongTreeHandoff {
        root: PathBuf,
        other_commit: String,
        original: std::cell::RefCell<Option<crate::verification::ExactTreeVerificationSlot>>,
        reacquired: std::cell::RefCell<Option<crate::verification::ExactTreeVerificationSlot>>,
    }

    impl VerificationSlotHandoff for WrongTreeHandoff {
        fn release(&self, _store: &BrokerStore) {
            drop(self.original.borrow_mut().take());
        }

        fn reacquire(
            &self,
            _keepalive: &mut dyn FnMut(),
        ) -> Result<Option<GitRepo>, crate::broker::BrokerOpError> {
            let mut slot =
                crate::verification::ExactTreeVerificationSlot::acquire(&self.root, "wrong-tree")?;
            let checkout = slot.materialize(&GitRepo::discover(&self.root)?, &self.other_commit)?;
            *self.reacquired.borrow_mut() = Some(slot);
            Ok(Some(checkout))
        }
    }

    fn loaded_then_calm_host() -> SequencedAdmissionHost {
        SequencedAdmissionHost::new(vec![
            Some(crate::gate_admission::LoadSample {
                load_1m: 50.0,
                cpus: 10,
            }),
            Some(crate::gate_admission::LoadSample {
                load_1m: 1.0,
                cpus: 10,
            }),
        ])
    }

    /// A gate that gave its slot back for host load runs only in a checkout
    /// of the tree it was admitted with; a re-acquired checkout of anything
    /// else is refused before the command starts.
    #[test]
    fn a_reacquired_checkout_of_another_tree_is_refused_before_the_gate_runs() {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repo");
        init_repo(&root);
        let admitted = GitRepo::discover(&root).unwrap().head_commit().unwrap();
        std::fs::write(root.join("file.txt"), "another tree\n").unwrap();
        git_in(&root, &["add", "-A"]);
        git_in(
            &root,
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-qm",
                "another tree",
            ],
        );
        let other = GitRepo::discover(&root).unwrap().head_commit().unwrap();
        let mut slot =
            crate::verification::ExactTreeVerificationSlot::acquire(&root, "admitted-tree")
                .unwrap();
        let checkout = slot
            .materialize(&GitRepo::discover(&root).unwrap(), &admitted)
            .unwrap();
        let handoff = WrongTreeHandoff {
            root: root.clone(),
            other_commit: other,
            original: std::cell::RefCell::new(Some(slot)),
            reacquired: std::cell::RefCell::new(None),
        };
        let mut gate = synthetic_gate("loaded", false, "touch ran");
        gate.max_load_per_cpu = Some(1.0);
        gate.resource_wait_seconds = 60;
        let mut store = BrokerStore::open(&owner.path().join("broker.db")).unwrap();
        let progress = Lines::default();
        let host = loaded_then_calm_host();
        let result = run_selections_with_admission(
            &mut store,
            &root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Bypass,
            GateRuntimeContext {
                fresh_checkout: true,
                progress: &progress,
                admission_host: &host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::Captured {
                    host_resource_db_path: Some(owner.path().join("resources.db")),
                    host_cache_dir: Some(owner.path().join("cache")),
                },
                slot_handoff: Some(&handoff),
            },
            |_, _| None,
            |_, _, _, _| None,
        );
        let lines = progress.0.into_inner().unwrap();
        let error = match result {
            Ok(outcomes) => panic!("a checkout of another tree ran: {outcomes:?} {lines:#?}"),
            Err(error) => error.to_string(),
        };
        assert!(
            error.contains("re-acquired verification checkout refused")
                && error.contains("differs from the tree that was admitted"),
            "{error}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.contains("loaded must wait (load)")),
            "host load, not owner locks or resources, released the slot: {lines:#?}"
        );
        assert!(
            handoff.original.borrow().is_none(),
            "the slot was never given back"
        );
        let reacquired = handoff.reacquired.borrow();
        let reacquired = reacquired.as_ref().expect("a slot was taken again");
        assert!(
            !reacquired.path().join("ran").exists(),
            "the gate ran in a checkout it never judged"
        );
    }

    /// A gate whose owner lock is held gives its slot back while it waits,
    /// and runs once the lock is free and it holds a slot again.
    #[test]
    fn a_gate_waiting_for_an_owner_lock_gives_its_slot_back() {
        let recorder = crate::phase_telemetry::Recorder::default();
        let _recording = crate::phase_telemetry::install(recorder.clone());
        const NAMESPACE: &str = "owner-handoff";
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repo");
        init_repo(&root);
        let commit = GitRepo::discover(&root).unwrap().head_commit().unwrap();
        let quiet = Lines::default();
        let held = GateOwnerLocks::acquire(
            &running_dir(&root).join("owners"),
            "owned",
            &[],
            "another submit",
            Duration::from_millis(100),
            &quiet,
            (owner.path(), None),
        )
        .unwrap();
        let root_plan = crate::verification::default_worktree_root_plan(&root);
        let mut slot = crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
            &root,
            NAMESPACE,
            1,
            &root_plan,
            Duration::from_secs(1),
            &mut |_, _| false,
        )
        .unwrap();
        let checkout = slot
            .as_mut()
            .unwrap()
            .materialize(&GitRepo::discover(&root).unwrap(), &commit)
            .unwrap();
        let (released, slot_given_back) = std::sync::mpsc::channel();
        let unlock = std::thread::spawn({
            let root = root.clone();
            move || {
                // The lock frees only once the gate's slot is free to take.
                let plan = crate::verification::default_worktree_root_plan(&root);
                let probe = crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
                    &root,
                    NAMESPACE,
                    1,
                    &plan,
                    Duration::from_secs(1),
                    &mut |waited, _| waited >= Duration::from_secs(60),
                )
                .unwrap();
                released.send(probe.is_some()).unwrap();
                drop(probe);
                drop(held);
            }
        });
        let gate = synthetic_gate("owned", false, "true");
        let mut store = BrokerStore::open(&owner.path().join("broker.db")).unwrap();
        let progress = Lines::default();
        let host = SequencedAdmissionHost::new(vec![None]);
        let handoff = crate::verification::PooledSlotHandoff::new(
            &mut slot, &root, NAMESPACE, 1, &root_plan, &commit, None,
        );
        let outcomes = run_selections_with_admission(
            &mut store,
            &root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Bypass,
            GateRuntimeContext {
                fresh_checkout: true,
                progress: &progress,
                admission_host: &host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::Captured {
                    host_resource_db_path: Some(owner.path().join("resources.db")),
                    host_cache_dir: Some(owner.path().join("cache")),
                },
                slot_handoff: Some(&handoff),
            },
            |_, _| None,
            |_, _, _, _| None,
        );
        let counts = handoff.counts();
        unlock.join().unwrap();
        let lines = progress.0.into_inner().unwrap();
        let outcomes = outcomes.unwrap_or_else(|error| panic!("{error}: {lines:#?}"));
        assert!(
            slot_given_back.recv().unwrap(),
            "the gate kept its slot while it waited for an owner lock: {lines:#?}"
        );
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Pass, "{outcomes:?}");
        assert_eq!(counts, (1, 1), "one release and one re-acquire");
        let (_, phases) = recorder.totals();
        for name in [
            "gate_load_admission",
            "gate_owner_lock_wait",
            "gate_resource_admission",
            "gate_command_setup",
            "gate_command_execution",
        ] {
            assert!(phases.contains_key(name), "missing {name}: {phases:?}");
        }
        assert!(
            lines
                .iter()
                .any(|line| line.contains("owned must wait (owner_locks)")),
            "{lines:#?}"
        );
        assert!(slot.is_some(), "the slot taken again is the caller's");
    }

    /// A gate that holds its cache lease but finds no free slot within the
    /// hold bound hands the lease on (here to a build queued for it) and
    /// queues again, instead of sitting on the cache while the slots stay
    /// busy. It runs once both are free.
    #[test]
    fn a_gate_holding_its_cache_hands_it_on_when_no_slot_frees_in_time() {
        const NAMESPACE: &str = "requeue-merge-sim";
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repo");
        init_repo(&root);
        let commit = GitRepo::discover(&root).unwrap().head_commit().unwrap();
        let resource_db = owner.path().join("host-state/resources.db");
        let storage = GateStorageLocations::Captured {
            host_resource_db_path: Some(resource_db.clone()),
            host_cache_dir: Some(owner.path().join("cache")),
        };
        let progress = std::sync::Arc::new(Lines::default());
        let (materialized, cache_owner) = std::sync::mpsc::channel();
        let (build_holds_cache, held) = std::sync::mpsc::channel::<()>();
        let waiter = std::thread::spawn({
            let root = root.clone();
            let commit = commit.clone();
            let database = owner.path().join("waiter.db");
            let storage = storage.clone();
            let progress = progress.clone();
            move || {
                let root_plan = crate::verification::default_worktree_root_plan(&root);
                let mut slot =
                    crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
                        &root,
                        NAMESPACE,
                        1,
                        &root_plan,
                        Duration::from_secs(1),
                        &mut |_, _| false,
                    )
                    .unwrap();
                let checkout = slot
                    .as_mut()
                    .unwrap()
                    .materialize(&GitRepo::discover(&root).unwrap(), &commit)
                    .unwrap();
                materialized
                    .send(git_origin_fingerprint(&checkout))
                    .unwrap();
                held.recv().unwrap();
                let mut gate = synthetic_gate("cached-build", false, "true");
                gate.managed_cache = Some(ManagedGateCache {
                    key: "shared-build".into(),
                    max_bytes: 1024 * 1024,
                });
                gate.resource_wait_seconds = 120;
                let mut store = BrokerStore::open(&database).unwrap();
                let host = SequencedAdmissionHost::new(vec![None]);
                let handoff = crate::verification::PooledSlotHandoff::new(
                    &mut slot, &root, NAMESPACE, 1, &root_plan, &commit, None,
                )
                .with_hold_bound(Duration::from_secs(1))
                // Re-queues until the build has had the cache, however many
                // bounds pass first; the cap has its own test.
                .with_requeue_limit(u32::MAX);
                let outcomes = run_selections_with_admission(
                    &mut store,
                    &root,
                    &checkout,
                    vec![Selection {
                        gate: &gate,
                        triggered_by: None,
                        owner_paths: Vec::new(),
                    }],
                    None,
                    CachePolicy::Bypass,
                    GateRuntimeContext {
                        fresh_checkout: true,
                        progress: &*progress,
                        admission_host: &host,
                        deadline: None,
                        comparison_base: None,
                        storage,
                        slot_handoff: Some(&handoff),
                    },
                    |_, _| None,
                    |_, _, _, _| None,
                );
                (outcomes, handoff.counts())
            }
        });
        let repository = cache_owner.recv_timeout(Duration::from_secs(60)).unwrap();
        let cache_request = |id: &str| crate::HostResourceRequest {
            schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
            request_id: id.into(),
            repository: repository.clone(),
            worktree_fingerprint: id.into(),
            run_id: id.into(),
            ttl_seconds: 300,
            holder_pid: Some(std::process::id()),
            resources: vec![crate::HostResourceRequirement {
                key: "managed_cache".into(),
                resource: crate::HostResourceKind::ExclusiveKey {
                    name: managed_cache_lease_name(&repository, "shared-build"),
                },
            }],
        };
        let mut coordinator = crate::HostResourceCoordinator::open(&resource_db).unwrap();
        let build = coordinator.acquire(&cache_request("long-build")).unwrap();
        build_holds_cache.send(()).unwrap();
        let lines = || progress.0.lock().unwrap().clone();
        let started = Instant::now();
        while !lines()
            .iter()
            .any(|line| line.contains("cached-build must wait (resources)"))
        {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "{:#?}",
                lines()
            );
            std::thread::sleep(Duration::from_millis(50));
        }

        // Another submit takes the slot the gate gave back and keeps it.
        let root_plan = crate::verification::default_worktree_root_plan(&root);
        let busy = crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
            &root,
            NAMESPACE,
            1,
            &root_plan,
            Duration::from_secs(1),
            &mut |waited, _| waited >= Duration::from_secs(20),
        )
        .unwrap()
        .expect("the gate kept its slot while it waited for the cache");
        // The build finishes; the gate takes the cache and waits for a slot.
        coordinator
            .release(
                &build.lease.lease_id,
                build.lease.generation,
                &build.ownership_token,
            )
            .unwrap();
        // The gate takes the cache, finds the slot still busy at its bound,
        // and gives the cache back.
        let started = Instant::now();
        while !lines()
            .iter()
            .any(|line| line.contains("found no free verification slot within"))
        {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "{:#?}",
                lines()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        // A second build queues for the cache; it gets it while the gate
        // still waits, because the gate hands the cache on at each bound.
        let second = coordinator
            .acquire_with_wait(
                &cache_request("second-build"),
                Duration::from_secs(60),
                |_| {},
            )
            .unwrap_or_else(|error| panic!("{error}: {:#?}", lines()));
        assert!(
            !waiter.is_finished(),
            "the gate finished while the slot was busy: {:#?}",
            lines()
        );
        coordinator
            .release(
                &second.lease.lease_id,
                second.lease.generation,
                &second.ownership_token,
            )
            .unwrap();
        drop(busy);
        let (outcomes, counts) = waiter.join().unwrap();
        let outcomes = outcomes.unwrap_or_else(|error| panic!("{error}: {:#?}", lines()));
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, GateStatus::Pass, "{outcomes:?}");
        assert_eq!(counts, (1, 1), "one release and one successful re-acquire");
    }

    /// A gate re-queues for its resources at most its limit of times; past
    /// it, the gate is deferred before it starts (retryable, no verdict) and
    /// its cache lease is free for others, instead of cycling between the
    /// resource queue and a busy slot pool for ever.
    #[test]
    fn a_gate_that_keeps_finding_no_slot_is_deferred_after_its_requeues() {
        const NAMESPACE: &str = "requeue-cap";
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repo");
        init_repo(&root);
        let commit = GitRepo::discover(&root).unwrap().head_commit().unwrap();
        let resource_db = owner.path().join("host-state/resources.db");
        let storage = GateStorageLocations::Captured {
            host_resource_db_path: Some(resource_db.clone()),
            host_cache_dir: Some(owner.path().join("cache")),
        };
        let progress = std::sync::Arc::new(Lines::default());
        let (materialized, cache_owner) = std::sync::mpsc::channel();
        let (build_holds_cache, held) = std::sync::mpsc::channel::<()>();
        let waiter = std::thread::spawn({
            let root = root.clone();
            let commit = commit.clone();
            let database = owner.path().join("waiter.db");
            let storage = storage.clone();
            let progress = progress.clone();
            move || {
                let root_plan = crate::verification::default_worktree_root_plan(&root);
                let mut slot =
                    crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
                        &root,
                        NAMESPACE,
                        1,
                        &root_plan,
                        Duration::from_secs(1),
                        &mut |_, _| false,
                    )
                    .unwrap();
                let checkout = slot
                    .as_mut()
                    .unwrap()
                    .materialize(&GitRepo::discover(&root).unwrap(), &commit)
                    .unwrap();
                materialized
                    .send(git_origin_fingerprint(&checkout))
                    .unwrap();
                held.recv().unwrap();
                let mut gate = synthetic_gate("cached-build", false, "touch ran");
                gate.managed_cache = Some(ManagedGateCache {
                    key: "shared-build".into(),
                    max_bytes: 1024 * 1024,
                });
                gate.resource_wait_seconds = 120;
                let mut store = BrokerStore::open(&database).unwrap();
                let host = SequencedAdmissionHost::new(vec![None]);
                let handoff = crate::verification::PooledSlotHandoff::new(
                    &mut slot, &root, NAMESPACE, 1, &root_plan, &commit, None,
                )
                .with_hold_bound(Duration::from_millis(500))
                .with_requeue_limit(1);
                let outcomes = run_selections_with_admission(
                    &mut store,
                    &root,
                    &checkout,
                    vec![Selection {
                        gate: &gate,
                        triggered_by: None,
                        owner_paths: Vec::new(),
                    }],
                    None,
                    CachePolicy::Bypass,
                    GateRuntimeContext {
                        fresh_checkout: true,
                        progress: &*progress,
                        admission_host: &host,
                        deadline: None,
                        comparison_base: None,
                        storage,
                        slot_handoff: Some(&handoff),
                    },
                    |_, _| None,
                    |_, _, _, _| None,
                );
                (outcomes, handoff.counts(), slot.is_some())
            }
        });
        let repository = cache_owner.recv_timeout(Duration::from_secs(60)).unwrap();
        let cache_request = |id: &str| crate::HostResourceRequest {
            schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
            request_id: id.into(),
            repository: repository.clone(),
            worktree_fingerprint: id.into(),
            run_id: id.into(),
            ttl_seconds: 300,
            holder_pid: Some(std::process::id()),
            resources: vec![crate::HostResourceRequirement {
                key: "managed_cache".into(),
                resource: crate::HostResourceKind::ExclusiveKey {
                    name: managed_cache_lease_name(&repository, "shared-build"),
                },
            }],
        };
        let mut coordinator = crate::HostResourceCoordinator::open(&resource_db).unwrap();
        let build = coordinator.acquire(&cache_request("long-build")).unwrap();
        build_holds_cache.send(()).unwrap();
        let lines = || progress.0.lock().unwrap().clone();
        let started = Instant::now();
        while !lines()
            .iter()
            .any(|line| line.contains("cached-build must wait (resources)"))
        {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "{:#?}",
                lines()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        // Another submit takes the given-back slot and keeps it throughout.
        let root_plan = crate::verification::default_worktree_root_plan(&root);
        let busy = crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
            &root,
            NAMESPACE,
            1,
            &root_plan,
            Duration::from_secs(1),
            &mut |waited, _| waited >= Duration::from_secs(20),
        )
        .unwrap()
        .expect("the gate kept its slot while it waited for the cache");
        coordinator
            .release(
                &build.lease.lease_id,
                build.lease.generation,
                &build.ownership_token,
            )
            .unwrap();
        let (outcomes, counts, held_a_slot) = waiter.join().unwrap();
        let outcomes = outcomes.unwrap_or_else(|error| panic!("{error}: {:#?}", lines()));
        assert_eq!(outcomes.len(), 1, "{outcomes:?}");
        assert_eq!(outcomes[0].status, GateStatus::Error, "{outcomes:?}");
        assert_eq!(counts, (1, 0), "released once, never taken again");
        assert!(!held_a_slot);
        let lines = lines();
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.contains("found no free verification slot within"))
                .count(),
            1,
            "one re-queue, then deferred: {lines:#?}"
        );
        assert!(
            lines.iter().any(|line| line.contains("could not start")
                && line.contains("no verification slot freed while the gate held")),
            "{lines:#?}"
        );
        assert!(!busy.path().join("ran").exists());
        // The deferred gate left the cache free.
        let after = coordinator.acquire(&cache_request("after")).unwrap();
        coordinator
            .release(
                &after.lease.lease_id,
                after.lease.generation,
                &after.ownership_token,
            )
            .unwrap();
        drop(busy);
    }

    /// An in-slot attempt that fails in a way the established path would
    /// retry or wait on (here the owner-lock directory cannot be created)
    /// gives the slot back before that path runs.
    #[test]
    fn a_failed_admission_probe_gives_the_slot_back() {
        const NAMESPACE: &str = "probe-error";
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repo");
        init_repo(&root);
        let commit = GitRepo::discover(&root).unwrap().head_commit().unwrap();
        let run_dir = running_dir(&root);
        std::fs::create_dir_all(&run_dir).unwrap();
        std::fs::write(run_dir.join("owners"), "not a directory\n").unwrap();
        let root_plan = crate::verification::default_worktree_root_plan(&root);
        let mut slot = crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
            &root,
            NAMESPACE,
            1,
            &root_plan,
            Duration::from_secs(1),
            &mut |_, _| false,
        )
        .unwrap();
        let checkout = slot
            .as_mut()
            .unwrap()
            .materialize(&GitRepo::discover(&root).unwrap(), &commit)
            .unwrap();
        let gate = synthetic_gate("owned", false, "true");
        let mut store = BrokerStore::open(&owner.path().join("broker.db")).unwrap();
        let progress = Lines::default();
        let host = SequencedAdmissionHost::new(vec![None]);
        let handoff = crate::verification::PooledSlotHandoff::new(
            &mut slot, &root, NAMESPACE, 1, &root_plan, &commit, None,
        );
        let result = run_selections_with_admission(
            &mut store,
            &root,
            &checkout,
            vec![Selection {
                gate: &gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            CachePolicy::Bypass,
            GateRuntimeContext {
                fresh_checkout: true,
                progress: &progress,
                admission_host: &host,
                deadline: None,
                comparison_base: None,
                storage: GateStorageLocations::Captured {
                    host_resource_db_path: Some(owner.path().join("resources.db")),
                    host_cache_dir: Some(owner.path().join("cache")),
                },
                slot_handoff: Some(&handoff),
            },
            |_, _| None,
            |_, _, _, _| None,
        );
        let counts = handoff.counts();
        let lines = progress.0.into_inner().unwrap();
        assert!(
            result.is_err(),
            "an unusable owner-lock directory was not reported"
        );
        assert_eq!(counts, (1, 0), "{lines:#?}");
        assert!(
            lines
                .iter()
                .any(|line| line.contains("owned must wait (probe_error)")),
            "{lines:#?}"
        );
        assert!(slot.is_none(), "the slot was kept through a failed probe");
    }
}
