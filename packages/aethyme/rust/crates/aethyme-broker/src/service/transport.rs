//! Private opt-in socket server. No repository is opened by a health request.

use super::protocol::{self, Pong, Request, Response};
use super::{job_protocol, job_runtime::JobRuntime};
use crate::file_lock::ExclusiveFileLock;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

mod accept_loop;
mod framing;
mod private_files;
mod requests;
mod responding;
mod runtime_directory;
mod server;

use framing::connect;
use framing::read_bytes;
use framing::read_message;
use framing::write_message;
pub(crate) use private_files::owner;
pub(crate) use private_files::private_coordination_file;
pub(crate) use private_files::private_directory;
use private_files::refusal;
pub use requests::job_request;
pub use requests::ping;
pub use requests::scoped_job_request;
use responding::respond;

const IO_TIMEOUT: Duration = Duration::from_secs(2);

const MAX_CLIENTS: usize = 16;

/// A foreground service. Dropping it removes only the socket inode it bound;
/// the permanent lock file remains to avoid splitting singleton ownership.
pub struct Server {
    listener: UnixListener,
    socket: PathBuf,
    socket_identity: (u64, u64),
    directory: RuntimeDirectory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DirectoryIdentity {
    pub(super) device: u64,
    pub(super) inode: u64,
    pub(super) lock_device: u64,
    pub(super) lock_inode: u64,
}

/// Keeps the singleton lock held until every job and client has drained.
#[derive(Clone)]
pub(crate) struct RuntimeDirectory {
    path: PathBuf,
    identity: DirectoryIdentity,
    _lock: Arc<ExclusiveFileLock>,
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Ok(metadata) = fs::symlink_metadata(&self.socket)
            && (metadata.dev(), metadata.ino()) == self.socket_identity
            && let Err(error) = fs::remove_file(&self.socket)
        {
            eprintln!("broker service: socket cleanup failed: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn failed_client_worker_spawn_drains_workers_already_started() {
        let root = tempfile::tempdir().unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = root.path().canonicalize().unwrap();
        let server = Server::bind(&path).unwrap();
        let mut first_client = UnixStream::connect(&server.socket).unwrap();
        protocol::write_frame(&mut first_client, &Request::ping(92)).unwrap();
        let _second_client = UnixStream::connect(&server.socket).unwrap();

        let (first_started_tx, first_started_rx) = mpsc::channel();
        let (release_first_tx, release_first_rx) = mpsc::channel();
        let (failure_entered_tx, failure_entered_rx) = mpsc::channel();
        let (return_failure_tx, return_failure_rx) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();
        let server_thread = thread::spawn(move || {
            let stop = AtomicBool::new(false);
            let mut attempts = 0;
            let mut release_first_rx = Some(release_first_rx);
            let result = server.serve_requests_until_with(&stop, None, None, |stream, jobs| {
                attempts += 1;
                if attempts == 1 {
                    let release = release_first_rx.take().unwrap();
                    let started = first_started_tx.clone();
                    thread::Builder::new()
                        .name("test-blocked-client".into())
                        .spawn(move || {
                            started.send(()).unwrap();
                            let _ = release.recv();
                            if let Err(error) = respond(stream, jobs.as_deref()) {
                                eprintln!("test broker service client: {error}");
                            }
                        })
                } else {
                    failure_entered_tx.send(()).unwrap();
                    return_failure_rx.recv().unwrap();
                    drop((stream, jobs));
                    Err(io::Error::other("injected client worker spawn failure"))
                }
            });
            result_tx.send((result, attempts)).unwrap();
        });

        first_started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("first handler did not start");
        failure_entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("second connection did not reach injected failure");
        return_failure_tx.send(()).unwrap();
        let early_return = result_rx.recv_timeout(Duration::from_millis(100));
        release_first_tx.send(()).unwrap();
        let (result, attempts) = match early_return {
            Ok(result) => {
                server_thread.join().unwrap();
                panic!("serve loop returned before draining its first handler: {result:?}");
            }
            Err(mpsc::RecvTimeoutError::Timeout) => result_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("serve loop did not return after the handler drained"),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                panic!("serve loop exited without reporting its result")
            }
        };
        server_thread.join().unwrap();
        assert_eq!(attempts, 2);
        assert_eq!(
            result.unwrap_err().to_string(),
            "injected client worker spawn failure"
        );
        let response: Response = read_message(&mut first_client).unwrap();
        assert_eq!(response.request_id, 92);
        assert!(response.result.is_ok());
    }

    #[test]
    fn nonblocking_client_completes_a_bounded_frame() {
        let (server, mut client) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        let inspection = server.try_clone().unwrap();
        let worker = thread::spawn(move || respond(server, None));
        let flags = || {
            // SAFETY: inspection owns this live descriptor; F_GETFL takes no pointer.
            let flags = unsafe { libc::fcntl(inspection.as_raw_fd(), libc::F_GETFL) };
            assert!(flags >= 0);
            flags
        };
        // The deadline adapter keeps nonblocking I/O even on platforms where
        // MSG_DONTWAIT alone does not bound a partially buffered send.
        assert_ne!(flags() & libc::O_NONBLOCK, 0);
        protocol::write_frame(&mut client, &Request::ping(91)).unwrap();
        let response: Response = read_message(&mut client).unwrap();
        worker.join().unwrap().unwrap();
        assert_ne!(flags() & libc::O_NONBLOCK, 0);
        assert_eq!(response.request_id, 91);
        assert!(response.result.is_ok());
    }
}
