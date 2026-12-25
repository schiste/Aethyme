//! Reading provider state.

use super::*;

impl<R: ChainReader, W: ChainWriter, C: ChainClock> Chain<'_, R, W, C> {
    pub(super) fn read<T>(&self, number: u64, stage: Stage, value: Result<T, String>) -> Step<T> {
        value.map_err(|error| {
            self.stop(
                number,
                stage,
                format!("reading the provider failed: {error}"),
                rerun_hint(),
                crate::exit_status::ENVIRONMENT,
            )
        })
    }

    /// The runs that decide `merge_commit`: see [`follow_superseded`]. Reads the
    /// branch only when a run was cancelled, and says once which run it follows.
    pub(super) fn deciding_runs(
        &mut self,
        number: u64,
        merge_commit: &str,
        base: &str,
        runs: &[RunState],
        followed: &mut BTreeSet<u64>,
    ) -> Step<Vec<RunState>> {
        let latest = latest_runs(runs);
        let Some(since) = latest
            .iter()
            .filter(|run| run.cancelled())
            .map(|run| run.started_at.as_str())
            .min()
        else {
            return Ok(latest);
        };
        let later = self.read(
            number,
            Stage::MainChecks,
            self.reader.pushes_since(base, since),
        )?;
        let deciding = follow_superseded(runs, &later);
        for run in &deciding {
            if !latest.contains(run) && followed.insert(run.id) {
                self.say(format!(
                    "#{number} {} on {} was cancelled by a newer {base} run; following run {}",
                    run.name,
                    short(merge_commit),
                    run.id
                ));
            }
        }
        Ok(deciding)
    }
}
