//! Taking a listing and keeping it for a while.

use super::*;

/// The clock observations are aged by.
fn now() -> Instant {
    Instant::now()
}

impl<P: OpenFileProbe> OpenFiles<P> {
    pub fn new(probe: P, refresh_after: Duration) -> Self {
        Self {
            probe,
            refresh_after,
            observation: None,
            probes: 0,
            probe_time: Duration::ZERO,
            refreshes: 0,
            renewals: 0,
            judged: 0,
            max_judged_per_observation: 0,
        }
    }

    fn take(&mut self) -> Observation {
        let started = now();
        let files = self.probe.observe();
        self.probes += 1;
        self.probe_time += now().saturating_duration_since(started);
        let paths = match &files {
            Ok(files) => files.iter().map(|file| file.path.clone()).collect(),
            Err(_) => HashSet::new(),
        };
        // Aged from when it started: it may reflect any moment of its run.
        Observation {
            taken: started,
            files,
            paths,
            judged: 0,
        }
    }

    /// The current observation, replaced first when older than
    /// `refresh_after`.
    pub(super) fn observation(&mut self) -> &mut Observation {
        let stale = self.observation.as_ref().is_some_and(|observation| {
            now().saturating_duration_since(observation.taken) > self.refresh_after
        });
        if stale {
            self.refreshes += 1;
        }
        match self.observation.take() {
            Some(current) if !stale => self.observation.insert(current),
            _ => {
                let fresh = self.take();
                self.observation.insert(fresh)
            }
        }
    }
}
