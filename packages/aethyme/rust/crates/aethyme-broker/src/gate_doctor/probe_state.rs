//! The state of a probe worktree before and after.

use super::*;

#[derive(Default)]
pub(super) struct ProbeState {
    pub(in super::super) tracked: Vec<String>,
    pub(in super::super) untracked: Vec<String>,
    pub(in super::super) ignored: Vec<String>,
}

impl ProbeState {
    pub(super) fn is_clean(&self) -> bool {
        self.tracked.is_empty() && self.untracked.is_empty() && self.ignored.is_empty()
    }

    pub(super) fn difference(&self, before: &Self) -> GateProbeMutations {
        GateProbeMutations {
            tracked: difference(&self.tracked, &before.tracked),
            untracked: difference(&self.untracked, &before.untracked),
            ignored: difference(&self.ignored, &before.ignored),
        }
    }
}

pub(super) fn capture_probe_state(root: &std::path::Path) -> Result<ProbeState, GateDoctorError> {
    let output = crate::git::git_command()
        .args([
            "status",
            "--porcelain=v1",
            "--ignored=matching",
            "--untracked-files=all",
            "-z",
        ])
        .current_dir(root)
        .output()
        .map_err(|error| GateDoctorError::Probe(error.to_string()))?;
    if !output.status.success() {
        return Err(GateDoctorError::Probe(format!(
            "cannot inspect disposable worktree state (exit {})",
            output.status.code().unwrap_or(-1)
        )));
    }
    let mut state = ProbeState::default();
    for record in output.stdout.split(|byte| *byte == 0) {
        if record.len() < 4 {
            continue;
        }
        let status = &record[..2];
        let path = String::from_utf8_lossy(&record[3..]).into_owned();
        match status {
            b"??" => state.untracked.push(path),
            b"!!" => state.ignored.push(path),
            _ => state.tracked.push(path),
        }
    }
    state.tracked.sort();
    state.tracked.dedup();
    state.untracked.sort();
    state.untracked.dedup();
    state.ignored.sort();
    state.ignored.dedup();
    Ok(state)
}

fn difference(after: &[String], before: &[String]) -> Vec<String> {
    after
        .iter()
        .filter(|path| before.binary_search(path).is_err())
        .cloned()
        .collect()
}
