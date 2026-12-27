//! Running queued jobs.

use super::*;

impl JobRuntime {
    pub(crate) fn run(&self, stop: &AtomicBool, local_stop: &AtomicBool) -> io::Result<()> {
        while !stop.load(Ordering::Acquire) && !local_stop.load(Ordering::Acquire) {
            let claim = self
                .store()?
                .claim_next(&self.generation, now_ms()?)
                .map_err(other)?;
            let Some(claim) = claim else {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            let job = self.store()?.get(claim.job().id).map_err(other)?;
            let completion = if job.repository != self.repository_key {
                JobCompletion::Failed {
                    message: "job repository does not match this service".into(),
                }
            } else if job.cancellation_requested
                || stop.load(Ordering::Acquire)
                || local_stop.load(Ordering::Acquire)
            {
                JobCompletion::Cancelled
            } else {
                let remaining = job.deadline_ms.saturating_sub(now_ms()?).min(MAX_JOB_MS);
                if remaining <= 0 {
                    JobCompletion::Failed {
                        message: "job deadline elapsed before execution".into(),
                    }
                } else {
                    let deadline = Instant::now() + Duration::from_millis(remaining as u64);
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        (self.planner)(&self.repository, &job.operation, deadline)
                    }))
                    .unwrap_or_else(|_| Err("GC planner panicked; work was not retried".into()));
                    if self
                        .store()?
                        .get(job.id)
                        .map_err(other)?
                        .cancellation_requested
                    {
                        JobCompletion::Cancelled
                    } else {
                        match result {
                            Ok(result) => JobCompletion::Succeeded { result },
                            Err(message) => JobCompletion::Failed {
                                message: bounded(&message),
                            },
                        }
                    }
                }
            };
            let mut store = self.store()?;
            match store.complete(&claim, &completion, now_ms()?) {
                Ok(_) => {}
                Err(JobError::Invalid(message)) => {
                    store
                        .complete(
                            &claim,
                            &JobCompletion::Failed {
                                message: bounded(&message),
                            },
                            now_ms()?,
                        )
                        .map_err(other)?;
                }
                Err(error) => return Err(other(error)),
            }
        }
        Ok(())
    }
}
