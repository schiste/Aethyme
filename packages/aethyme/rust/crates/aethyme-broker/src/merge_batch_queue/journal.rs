//! Reading and editing the queue state file.

use super::*;

impl QueueGeneration {
    pub(super) fn read(file: &File) -> io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt as _;

        let metadata = file.metadata()?;
        Ok(Self {
            #[cfg(unix)]
            device: metadata.dev(),
            #[cfg(unix)]
            inode: metadata.ino(),
            modified: metadata.modified()?,
            bytes: metadata.len(),
        })
    }
}

impl Ticket {
    pub(super) fn edit<T>(
        &self,
        lock_budget: Duration,
        accept_new_boot: bool,
        edit: impl FnOnce(&mut State) -> T,
    ) -> io::Result<T> {
        let started = Instant::now();
        let lock_file = queue_file(&self.directory.join("lock"), true)?;
        let _lock = loop {
            if let Some(lock) = ExclusiveFileLock::try_acquire(lock_file.try_clone()?)? {
                break lock;
            }
            if started.elapsed() >= lock_budget {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "submit batch queue is busy",
                ));
            }
            std::thread::sleep(Duration::from_millis(4));
        };
        let mut state = self.read()?;
        if state.boot_id != self.boot_id {
            if !accept_new_boot {
                return Err(io::Error::other(
                    "submit batch queue belongs to another boot",
                ));
            }
            state.remove_stale_boot_markers(&self.directory);
            state = State {
                boot_id: self.boot_id.clone(),
                ..State::default()
            };
        }
        let result = edit(&mut state);
        let mut tmp = tempfile::NamedTempFile::new_in(&self.directory)?;
        serde_json::to_writer(&mut tmp, &state)?;
        tmp.flush()?;
        if tmp.as_file().metadata()?.len() > MAX_STATE_BYTES {
            return Err(io::Error::other("submit batch queue state is too large"));
        }
        tmp.persist(self.directory.join("state.json"))?;
        Ok(result)
    }

    pub(super) fn read(&self) -> io::Result<State> {
        match queue_file(&self.directory.join("state.json"), false) {
            Ok(file) => read_state(&file, file.metadata()?.len()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(State::default()),
            Err(error) => Err(error),
        }
    }

    pub(super) fn observe<T>(&self, inspect: impl FnOnce(Option<&Claim>) -> T) -> io::Result<T> {
        let mut observed = self.observed.borrow_mut();
        let file = match queue_file(&self.directory.join("state.json"), false) {
            Ok(file) => file,
            Err(error) => {
                *observed = None;
                return Err(error);
            }
        };
        let generation = QueueGeneration::read(&file)?;
        if let Some(snapshot) = &*observed
            && snapshot.generation == generation
        {
            return Ok(inspect(snapshot.claim.as_ref()));
        }
        *observed = None;
        let _phase = crate::phase_telemetry::span("submit_queued_batch_read_snapshot");
        let state = read_state(&file, generation.bytes)?;
        if state.boot_id != self.boot_id {
            return Err(io::Error::other(
                "submit batch queue belongs to another boot",
            ));
        }
        let claim = state.claim_for(&self.waiter).cloned();
        let result = inspect(claim.as_ref());
        *observed = Some(QueueSnapshot {
            _file: file,
            generation,
            claim,
        });
        Ok(result)
    }
}
