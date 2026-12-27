//! Reading blobs, one or many.

use super::*;

impl GitRepo {
    /// Blob id of `path` at `rev`, or `None` when the path does not exist there.
    /// Comparing blob ids is how "this change is already present" is decided
    /// without replaying the patch.
    pub fn blob_at(&self, rev: &str, path: &str) -> Option<String> {
        self.blob_at_for_batch(rev, path).ok().flatten()
    }

    /// [`Self::blob_at`] while preserving failures that make an ownership
    /// comparison incomplete. A quiet missing-path result is the only Git
    /// failure interpreted as absence; timeouts and other failures propagate.
    fn blob_at_for_batch(&self, rev: &str, path: &str) -> Result<Option<String>, GitError> {
        let spec = format!("{rev}:{path}");
        match run_git(&self.root, &["rev-parse", "--verify", "--quiet", &spec]) {
            Ok(value) => Ok((!value.is_empty()).then_some(value)),
            Err(GitError::Git { stderr, .. }) if stderr.is_empty() => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// [`GitRepo::blob_at`] for many `(rev, path)` pairs, answered in input
    /// order and with exactly its answers.
    ///
    /// A landing search asks this question for every candidate commit, and
    /// one `rev-parse` per question made that search too slow for the routine
    /// cleanup plan behind `broker status`. `cat-file --batch-check` answers
    /// the whole list in a single spawn.
    ///
    /// The answer is the object id at the path whatever its kind, as
    /// `rev-parse` gives it: a gitlink answers its submodule commit and a
    /// directory its tree. Answering only blobs made two different submodule
    /// pointers both `None`, so a session that only moved one compared equal
    /// to its own base and read as already represented.
    ///
    /// The batch protocol is line-delimited, and NUL-delimited output (`-Z`)
    /// needs Git 2.42, above [`crate::MINIMUM_GIT_VERSION`]. A query holding a
    /// newline would be split in two, and Git strips a trailing carriage
    /// return from each line, so those rare queries are read one at a time.
    /// The full list is bounded by count, staged input bytes, output bytes and
    /// the active Git deadline; inability to complete any path read is an
    /// error, never an absent object.
    pub fn objects_at_many(
        &self,
        queries: &[(&str, &str)],
    ) -> Result<Vec<Option<String>>, GitError> {
        let args = "cat-file --batch-check";
        if queries.len() > MAX_GIT_BATCH_QUERY_COUNT {
            return Err(GitError::Git {
                args: args.into(),
                stderr: format!("Git batch exceeded {MAX_GIT_BATCH_QUERY_COUNT} queries"),
            });
        }
        let started = Instant::now();
        let deadline = effective_git_deadline(args, git_timeout(), started)?;
        let _deadline = limit_git_until(deadline);
        checked_git_batch_check_input_len(queries, MAX_GIT_BATCH_INPUT_BYTES, deadline)
            .map_err(|error| git_batch_input_error(args, started, deadline, error))?;
        let line_safe = |text: &str| !text.contains(['\n', '\r']);
        let (batched, single): (Vec<usize>, Vec<usize>) = (0..queries.len())
            .partition(|&index| line_safe(queries[index].0) && line_safe(queries[index].1));
        let mut answers = vec![None; queries.len()];
        for index in single {
            let (rev, path) = queries[index];
            answers[index] = self.blob_at_for_batch(rev, path)?;
        }
        let read = self.batch_check_objects(
            &batched
                .iter()
                .map(|&index| queries[index])
                .collect::<Vec<_>>(),
        )?;
        for (index, answer) in batched.into_iter().zip(read) {
            answers[index] = answer;
        }
        if Instant::now() >= deadline {
            note_git_timeout();
            return Err(GitError::timed_out_running(
                args,
                Some(&self.root),
                started,
                deadline_is_outer(deadline),
                deadline.saturating_duration_since(started),
            ));
        }
        Ok(answers)
    }
}
