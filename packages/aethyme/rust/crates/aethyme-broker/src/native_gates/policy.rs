//! The policy a job runs under.

use super::*;

pub(super) struct Policy {
    pub(in super::super) gates: Vec<crate::gates::Gate>,
    pub(in super::super) present: bool,
    pub(in super::super) graph: aethyme_graph_storage::GraphIntegrityPolicy,
    pub(in super::super) trust: crate::broker::gate_trust::GatePolicy,
    pub(in super::super) gate_sha: Option<String>,
    pub(in super::super) graph_sha: Option<String>,
    pub(in super::super) prepare_sha: Option<String>,
}

fn raw_text(repo: &Path, base: &CommitOid, path: &str) -> Result<Option<String>, NativeGateError> {
    archive::raw_file_at_commit(repo, base, path.as_bytes())?
        .map(|bytes| String::from_utf8(bytes).map_err(|_| NativeGateError::Mismatch))
        .transpose()
}

fn optional_sha(text: &Option<String>) -> Option<String> {
    text.as_ref().map(|s| ObjectDigest::of(s.as_bytes()).hex())
}

/// A committed `.aethyme/<stem>` in either format (#1223), as TOML text.
fn config_text(
    repo: &Path,
    base: &CommitOid,
    stem: &str,
) -> Result<Option<String>, NativeGateError> {
    aethyme_config::try_read_config_text_with(aethyme_config::CONFIG_DIR, stem, |relpath| {
        raw_text(repo, base, relpath)
    })?
    .and_then(|text| {
        text.map(|text| text.toml_text().map(|toml| toml.into_owned()))
            .transpose()
    })
    .map_err(|error| NativeGateError::Unsupported(error.to_string()))
}

pub(super) fn policy(repo: &Path, base: &CommitOid) -> Result<Policy, NativeGateError> {
    let gate = config_text(repo, base, "gates")?;
    let graph = config_text(repo, base, "config")?;
    let prepare = config_text(repo, base, "prepare")?;
    let gates = gate
        .as_ref()
        .map(|s| crate::gates::parse_gates(s))
        .transpose()?
        .unwrap_or_default();
    // No unbounded legacy gate definitions are admitted by this finite profile.
    if gates.len() > 32
        || gates.iter().any(|g| {
            g.timeout_seconds.is_none_or(|t| t == 0 || t > 60)
                || g.resource_wait_seconds > 60
                || g.managed_cache.is_some()
        })
    {
        return Err(NativeGateError::Unsupported(
            "require at most 32 gates, each with a 1..60 second timeout, at most 60 seconds admission wait, and no managed cache".into(),
        ));
    }
    let preparation = prepare
        .as_ref()
        .map(|s| crate::preparation::parse_config(s))
        .transpose()?;
    let graph_policy = graph
        .as_ref()
        .map(|s| aethyme_graph_storage::GraphIntegrityPolicy::parse(s))
        .transpose()
        .map_err(|_| NativeGateError::Mismatch)?
        .unwrap_or_default();
    Ok(Policy {
        trust: crate::broker::gate_trust::GatePolicy::from_parts(&gates, preparation.as_ref()),
        present: gate.is_some(),
        gates,
        graph: graph_policy,
        gate_sha: optional_sha(&gate),
        graph_sha: optional_sha(&graph),
        prepare_sha: optional_sha(&prepare),
    })
}
