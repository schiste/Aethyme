//! Whether a transcript or its agent is in use.

use super::*;

/// The project directory name of a Claude transcript (its parent's name).
fn claude_project(transcript: &Transcript) -> String {
    transcript
        .path
        .parent()
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Whether a Claude transcript may belong to a live session, from a process
/// listing: `Err` when the listing is unavailable.
pub(super) fn claude_check(
    processes: &Result<Vec<ClaudeProcess>, String>,
    transcript: &Transcript,
) -> Result<(), SkipReason> {
    match processes {
        Err(_) => Err(SkipReason::ProcessCheckUnavailable),
        Ok(processes) => {
            if agents::claude_session_live(
                processes,
                &claude_project(transcript),
                transcript.agent_session_id.as_deref(),
            ) {
                Err(SkipReason::AgentRunning)
            } else {
                Ok(())
            }
        }
    }
}

pub(super) fn open_state<P: OpenFileProbe>(
    layout: &providers::Layout,
    probes: &mut Probes<'_, P>,
    transcript: &Transcript,
) -> eligibility::OpenState {
    match layout.open_root(transcript.provider) {
        Some(_) => probes.open_files.state_of(&transcript.path),
        None => eligibility::OpenState::Unknown,
    }
}

/// Whether no agent process may be the transcript's live session. Lists
/// the processes once per `listed`.
pub(super) fn agent_check<P>(
    probes: &mut Probes<'_, P>,
    listed: &mut Option<Result<Vec<ClaudeProcess>, String>>,
    transcript: &Transcript,
) -> Result<(), SkipReason> {
    if transcript.provider != Provider::Claude {
        return Ok(());
    }
    claude_check(
        listed.get_or_insert_with(|| probes.agents.claude_processes()),
        transcript,
    )
}
