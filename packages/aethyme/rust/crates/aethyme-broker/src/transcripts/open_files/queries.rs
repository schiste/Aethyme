//! What the listing says about one path or root.

use super::*;

impl<P: OpenFileProbe> OpenFiles<P> {
    /// Whether `path` is open, from an observation at most `refresh_after`
    /// old (the one [`renew`](Self::renew) asked for, when it did).
    pub fn state_of(&mut self, path: &Path) -> OpenState {
        let canonical = fs::canonicalize(path).ok();
        let observation = self.observation();
        observation.judged += 1;
        let judged = observation.judged;
        let state = match &observation.files {
            Err(_) => OpenState::Unknown,
            Ok(_) => {
                let open = observation.paths.contains(path)
                    || canonical
                        .as_ref()
                        .is_some_and(|canonical| observation.paths.contains(canonical));
                if open {
                    OpenState::Open
                } else {
                    OpenState::Closed
                }
            }
        };
        self.judged += 1;
        self.max_judged_per_observation = self.max_judged_per_observation.max(judged);
        state
    }

    /// Make the next judgement take a new observation: used once per batch
    /// of removals, after the batch's last copy was verified.
    pub fn renew(&mut self) {
        self.observation = None;
        self.renewals += 1;
    }

    /// Whether `path` is open, from an observation taken now. Used by
    /// restore, which judges one file and can afford it.
    pub fn fresh_state_of(&mut self, path: &Path) -> OpenState {
        self.renew();
        self.state_of(path)
    }

    /// Every open file beneath `root`, from an observation at most
    /// `refresh_after` old.
    pub fn holders(&mut self, root: &Path) -> Result<Vec<OpenFile>, String> {
        let canonical_root = fs::canonicalize(root).ok();
        let files = self
            .observation()
            .files
            .as_ref()
            .map_err(|error| error.clone())?;
        Ok(files
            .iter()
            .filter(|file| descends(&file.path, root, canonical_root.as_deref()))
            .cloned()
            .collect())
    }
}
