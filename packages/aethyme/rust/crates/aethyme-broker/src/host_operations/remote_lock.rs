//! The lock held for one remote.

use super::*;

pub(super) struct HostRemoteLock {
    pub(super) _lock: ExclusiveFileLock,
    pub(super) _compatibility: Option<SharedFileLock>,
}

impl HostRemoteLock {
    pub(super) fn acquire_with_deadline(
        state_directory: &Path,
        remote_key: &str,
        deadline: Option<std::time::Instant>,
    ) -> Result<Self, HostOperationError> {
        let directory = state_directory.join("operation-locks");
        create_private_directory(&directory)?;
        let open = |key: &str| {
            let digest = format!("{:x}", Sha256::digest(key.as_bytes()));
            let path = directory.join(format!("{digest}.lock"));
            let file = open_lock_file(&path).map_err(|source| io_error(&path, source))?;
            protect(&path, false)?;
            Ok::<_, HostOperationError>((path, file))
        };
        let pause = || {
            if deadline.is_some_and(|at| std::time::Instant::now() >= at) {
                Err(HostOperationError::LockDeadline {
                    remote_key: remote_key.into(),
                })
            } else {
                std::thread::sleep(std::time::Duration::from_millis(20));
                Ok(())
            }
        };
        let compatibility = if let Some((parent, _)) = remote_key.split_once("::git-ref/") {
            loop {
                let (path, file) = open(parent)?;
                if let Some(lock) =
                    SharedFileLock::try_acquire(file).map_err(|source| io_error(&path, source))?
                {
                    break Some(lock);
                }
                pause()?;
            }
        } else {
            None
        };
        let lock = loop {
            let (path, file) = open(remote_key)?;
            if let Some(lock) =
                ExclusiveFileLock::try_acquire(file).map_err(|source| io_error(&path, source))?
            {
                break lock;
            }
            pause()?;
        };
        Ok(Self {
            _lock: lock,
            _compatibility: compatibility,
        })
    }
}
