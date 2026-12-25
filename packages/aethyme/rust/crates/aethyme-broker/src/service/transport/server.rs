//! Binding the server and choosing what it serves.

use super::*;

impl Server {
    /// The operator creates the private runtime directory explicitly. A stale
    /// socket can be removed only after acquiring the permanent singleton lock.
    pub fn bind(directory: &Path) -> io::Result<Self> {
        let directory_metadata = private_directory(directory)?;
        let lock_path = directory.join("broker-service.lock");
        let file = private_coordination_file(&lock_path)?;
        let opened = file.metadata()?;
        let lock = ExclusiveFileLock::try_acquire(file)?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::AddrInUse,
                "broker service already owns this directory",
            )
        })?;
        let named = fs::symlink_metadata(&lock_path)?;
        let current_directory = private_directory(directory)?;
        if (opened.dev(), opened.ino()) != (named.dev(), named.ino())
            || (directory_metadata.dev(), directory_metadata.ino())
                != (current_directory.dev(), current_directory.ino())
        {
            return Err(refusal("service directory or lock changed during startup"));
        }
        let socket = directory.join("broker-service.sock");
        match fs::symlink_metadata(&socket) {
            Ok(metadata) if metadata.file_type().is_socket() && metadata.uid() == owner() => {
                // Do not unlink a responsive endpoint, even if its lock was
                // replaced by an operator or created by an older service.
                match UnixStream::connect(&socket) {
                    Ok(_) => {
                        return Err(io::Error::new(
                            io::ErrorKind::AddrInUse,
                            "broker service socket is live",
                        ));
                    }
                    Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {}
                    Err(error) => return Err(error),
                }
                fs::remove_file(&socket)?;
            }
            Ok(_) => return Err(refusal("service socket path is not an owned socket")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let listener = UnixListener::bind(&socket)?;
        let metadata = fs::symlink_metadata(&socket)?;
        let server = Self {
            listener,
            socket,
            socket_identity: (metadata.dev(), metadata.ino()),
            directory: RuntimeDirectory {
                path: directory.into(),
                identity: DirectoryIdentity {
                    device: directory_metadata.dev(),
                    inode: directory_metadata.ino(),
                    lock_device: opened.dev(),
                    lock_inode: opened.ino(),
                },
                _lock: Arc::new(lock),
            },
        };
        fs::set_permissions(&server.socket, fs::Permissions::from_mode(0o600))?;
        server.listener.set_nonblocking(true)?;
        Ok(server)
    }

    pub(crate) fn runtime_directory(&self) -> io::Result<RuntimeDirectory> {
        self.directory.validate()?;
        Ok(self.directory.clone())
    }

    /// Bounded independent clients keep a partial frame from blocking every
    /// request. On orderly stop, drain all workers before releasing ownership.
    pub fn serve_until(&self, stop: &AtomicBool) -> io::Result<()> {
        self.serve_requests_until(stop, None, None)
    }

    pub(crate) fn serve_jobs_until(
        &self,
        stop: &AtomicBool,
        jobs: Arc<JobRuntime>,
    ) -> io::Result<()> {
        let worker_stop = AtomicBool::new(false);
        struct StopOnDrop<'a>(&'a AtomicBool);
        impl Drop for StopOnDrop<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        thread::scope(|scope| {
            let worker = scope.spawn(|| {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    jobs.run(stop, &worker_stop)
                }))
                .unwrap_or_else(|_| Err(io::Error::other("job worker panicked")));
                worker_stop.store(true, Ordering::Release);
                result
            });
            let drain = StopOnDrop(&worker_stop);
            let result = self.serve_requests_until(stop, Some(&worker_stop), Some(&jobs));
            drop(drain);
            let worker_result = worker
                .join()
                .map_err(|_| io::Error::other("job worker panicked"))?;
            result.and(worker_result)
        })
    }
}
