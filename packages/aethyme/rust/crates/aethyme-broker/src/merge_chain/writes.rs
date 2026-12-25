//! Coordinated provider writes.

use super::*;

impl<R: ChainReader, W: ChainWriter, C: ChainClock> Chain<'_, R, W, C> {
    /// GitHub refusing an update-branch because the merge conflicts. Nothing
    /// was written, whatever the journal recorded: the refusal is the answer.
    fn update_conflict(&self, number: u64, operation: i64, detail: &str) -> Box<ChainStop> {
        self.stop(
            number,
            Stage::UpdateBranch,
            format!(
                "GitHub cannot update pull request #{number} onto its base: the branches \
                 conflict (operation {operation}): {detail}"
            ),
            format!(
                "sync the pull request branch onto its base and resolve the conflicts \
                 (`aethyme broker sync --session <its session>`), push, then {}; if \
                 operation {operation} is recorded as outcome_unknown, reconcile it first: \
                 `aethyme broker advanced operations reconcile --operation {operation} \
                 --outcome failed --reason \"update-branch refused: merge conflict\"`",
                rerun_hint()
            ),
            crate::exit_status::FAILED,
        )
    }

    pub(super) fn write(&mut self, number: u64, stage: Stage, args: Vec<String>) -> Step<i64> {
        let printed = args.join(" ");
        match self.writer.write(args) {
            Ok(
                WriteOutcome::Failed { operation, detail }
                | WriteOutcome::Unknown {
                    operation, detail, ..
                },
            ) if stage == Stage::UpdateBranch && is_update_conflict(&detail) => {
                Err(self.update_conflict(number, operation, &detail))
            }
            Ok(WriteOutcome::Succeeded { operation }) => {
                self.say(format!(
                    "#{number} {}: gh {printed} (operation {operation})",
                    stage.label()
                ));
                Ok(operation)
            }
            Ok(WriteOutcome::Failed { operation, detail }) => Err(self.stop(
                number,
                stage,
                format!("gh {printed} failed (operation {operation}): {detail}"),
                format!(
                    "inspect `aethyme broker advanced operations show {operation}`, fix the \
                     cause, then {}",
                    rerun_hint()
                ),
                crate::exit_status::FAILED,
            )),
            Ok(WriteOutcome::Unknown {
                operation,
                recovery,
                ..
            }) => Err(self.stop(
                number,
                stage,
                format!("the outcome of gh {printed} is unknown (operation {operation})"),
                recovery,
                crate::exit_status::OUTCOME_UNKNOWN,
            )),
            Err(error) => Err(self.stop(
                number,
                stage,
                format!("gh {printed} was not run: {error}"),
                rerun_hint(),
                crate::exit_status::REFUSED,
            )),
        }
    }
}

/// GitHub's refusal of an update-branch whose merge would conflict
/// (`Cannot update PR branch due to conflicts`).
fn is_update_conflict(detail: &str) -> bool {
    let detail = detail.to_ascii_lowercase();
    detail.contains("cannot update pr branch") || detail.contains("merge conflict")
}

pub(super) fn short(sha: &str) -> &str {
    sha.get(..12).unwrap_or(sha)
}
