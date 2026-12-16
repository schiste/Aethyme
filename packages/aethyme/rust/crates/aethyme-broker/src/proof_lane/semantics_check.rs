//! The flight lane's shared semantics must not change during a session.
//!
//! The skill's `semantics/` tree is trusted: later sessions and other
//! projects load its `.lake` build outputs (`.olean`, `.trace`). The adapter
//! builds it itself and denies the agent every write under it, but the broker
//! does not take its word: the broker alone decides what is checked.
//!
//! - The semantics directory is `<skill dir>/semantics`, the skill dir being
//!   `[proof.flight] skill_dir` or the broker's `CODE_PROOF_SKILL_DIR`; it is
//!   handed to the adapter in `target.json`.
//! - Whether the session may extend the semantics is
//!   `allow_semantics_extension` from the configuration, never a claim.
//! - The digest (`semantics_digest`) is taken right before the adapter is
//!   launched and again after it exits. A difference, an unreadable tree, or a
//!   semantics that cannot be digested at all makes the result an error.
//!
//! What the adapter reports is only recorded (`adapter_claims`). A session
//! that never started the agent (`adapter_unavailable`, no tokens) is exempt:
//! the adapter's own pre-session build is the one trusted writer.

use std::path::PathBuf;

use super::adapter::AdapterRun;
use super::config_lane::ProjectLaneConfig;
use super::lane::ProjectLane;
use super::ledger::ProofOutcome;
use super::semantics_digest::digest;

/// The reason recorded when the build outputs changed.
pub(super) const CHANGED_REASON: &str = "semantics build outputs changed during the session";

/// What the broker saw of the semantics right before the adapter ran.
pub(super) struct Snapshot {
    dir: Option<PathBuf>,
    before: Result<String, String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Not the flight lane, or the agent never ran.
    NotApplicable,
    /// The configuration lets the session extend the semantics.
    Extended,
    /// The recomputed digest equals the one before the session.
    Intact,
    /// The result is not trusted, for this reason.
    Refused(String),
}

/// The skill directory: the configured one, else the broker's environment.
pub(super) fn skill_dir(config: &ProjectLaneConfig) -> Option<PathBuf> {
    config.skill_dir.clone().map(PathBuf::from).or_else(|| {
        std::env::var_os("CODE_PROOF_SKILL_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    })
}

/// Digest the semantics before the adapter is launched.
pub(super) fn snapshot(lane: ProjectLane, config: &ProjectLaneConfig) -> Snapshot {
    let dir = skill_dir(config).map(|skill| skill.join("semantics"));
    let before = match (
        &dir,
        lane == ProjectLane::Flight && !config.allow_semantics_extension,
    ) {
        (_, false) => Err("not checked".to_string()),
        (None, true) => Err("no skill directory is configured ([proof.flight] skill_dir)".into()),
        (Some(dir), true) if !dir.is_dir() => {
            Err(format!("the shared semantics {} is missing", dir.display()))
        }
        (Some(dir), true) => digest(dir).map_err(|error| error.to_string()),
    };
    Snapshot { dir, before }
}

/// Judge the finished session against the configuration and the disk.
pub(super) fn verify(
    (lane, config): (ProjectLane, &ProjectLaneConfig),
    snapshot: &Snapshot,
    run: &AdapterRun,
) -> Verdict {
    if lane != ProjectLane::Flight {
        return Verdict::NotApplicable;
    }
    if config.allow_semantics_extension {
        return Verdict::Extended;
    }
    if run.outcome == ProofOutcome::AdapterUnavailable && run.tokens.total() == 0 {
        return Verdict::NotApplicable;
    }
    if run
        .claims
        .as_ref()
        .and_then(|claims| claims.semantics_extended)
        == Some(true)
    {
        return Verdict::Refused(
            "the adapter reported extending the shared semantics, which the configuration does not allow"
                .into(),
        );
    }
    let (Ok(before), Some(dir)) = (&snapshot.before, &snapshot.dir) else {
        let why = snapshot.before.as_ref().err().cloned().unwrap_or_default();
        return Verdict::Refused(format!("cannot digest the shared semantics: {why}"));
    };
    match digest(dir) {
        Ok(after) if after == *before => Verdict::Intact,
        Ok(_) => Verdict::Refused(CHANGED_REASON.into()),
        Err(error) => Verdict::Refused(format!(
            "cannot digest the shared semantics after the session: {error}"
        )),
    }
}
