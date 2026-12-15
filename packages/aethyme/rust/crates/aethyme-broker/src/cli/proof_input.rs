//! What the `proof` verbs read before they run: the session's facts, the
//! main checkout, and the request handed to the lane.

use std::path::{Path, PathBuf};

use super::*;
use crate::proof_lane::ProofRequest;

/// The session facts a plan or run needs, read from a broker snapshot that
/// is closed again before any adapter starts.
pub(super) struct SessionFacts {
    pub(super) checkout: PathBuf,
    pub(super) base: Option<String>,
    pub(super) pr: Option<u64>,
    pub(super) scratch: PathBuf,
}

pub(super) fn session_facts(session_id: i64) -> Result<SessionFacts, UsageError> {
    let broker = open_broker(true)?;
    let session = broker.store_ref().session(session_id)?;
    let pr = broker
        .store_ref()
        .session_pull_request_watch(session_id)
        .ok()
        .flatten()
        .and_then(|watch| u64::try_from(watch.pr_number).ok());
    let checkout = PathBuf::from(&session.worktree_path);
    // Never inside the live worktree: an export there would show as untracked.
    let scratch = broker
        .session_scratch_dir(session_id)
        .unwrap_or_else(|| broker.main_root().join(".aethyme/run/proof-scratch"));
    Ok(SessionFacts {
        base: session.diff_base.clone(),
        checkout,
        pr,
        scratch,
    })
}

pub(super) fn main_root(cwd: &Path) -> Result<PathBuf, UsageError> {
    crate::GitRepo::discover(cwd)
        .and_then(|repo| repo.main_root())
        .map_err(|error| UsageError::Message(format!("not inside a Git checkout: {error}")))
}

pub(super) fn request(
    parsed: &Parsed,
    main_root: &Path,
    cwd: &Path,
) -> Result<ProofRequest, UsageError> {
    let facts = parsed.session.map(session_facts).transpose()?;
    let checkout = facts
        .as_ref()
        .map_or_else(|| cwd.to_path_buf(), |facts| facts.checkout.clone());
    Ok(ProofRequest {
        main_root: main_root.to_path_buf(),
        session_id: parsed.session,
        pr: facts.as_ref().and_then(|facts| facts.pr),
        session_base: facts.as_ref().and_then(|facts| facts.base.clone()),
        base: parsed.base.clone(),
        head: parsed.head.clone().unwrap_or_else(|| "HEAD".into()),
        scratch: facts.map_or_else(
            || main_root.join(".aethyme/run/proof-scratch"),
            |facts| facts.scratch,
        ),
        checkout,
    })
}

pub(super) fn request_disabled(main_root: &Path) -> ProofRequest {
    ProofRequest {
        main_root: main_root.to_path_buf(),
        checkout: main_root.to_path_buf(),
        session_id: None,
        pr: None,
        session_base: None,
        base: None,
        head: String::new(),
        scratch: main_root.to_path_buf(),
    }
}
