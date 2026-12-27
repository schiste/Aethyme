//! Accepting clients and handing them to workers.

use super::*;

impl Server {
    pub(super) fn serve_requests_until(
        &self,
        stop: &AtomicBool,
        worker_stop: Option<&AtomicBool>,
        jobs: Option<&Arc<JobRuntime>>,
    ) -> io::Result<()> {
        self.serve_requests_until_with(stop, worker_stop, jobs, spawn_client_worker)
    }

    pub(super) fn serve_requests_until_with<S>(
        &self,
        stop: &AtomicBool,
        worker_stop: Option<&AtomicBool>,
        jobs: Option<&Arc<JobRuntime>>,
        mut spawn_worker: S,
    ) -> io::Result<()>
    where
        S: FnMut(UnixStream, Option<Arc<JobRuntime>>) -> io::Result<JoinHandle<()>>,
    {
        let mut workers: Vec<JoinHandle<()>> = Vec::new();
        let result = (|| {
            while !stop.load(Ordering::Acquire)
                && !worker_stop.is_some_and(|stop| stop.load(Ordering::Acquire))
            {
                let mut active = Vec::new();
                for worker in workers.drain(..) {
                    if worker.is_finished() {
                        join_worker(worker);
                    } else {
                        active.push(worker);
                    }
                }
                workers = active;
                match self.listener.accept() {
                    Ok((stream, _)) if workers.len() < MAX_CLIENTS => {
                        let jobs = jobs.cloned();
                        workers.push(spawn_worker(stream, jobs)?);
                    }
                    Ok(_) => {} // Bounded overload: close without claiming execution.
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(20));
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => return Err(error),
                }
            }
            Ok(())
        })();
        for worker in workers {
            join_worker(worker);
        }
        result
    }
}

fn spawn_client_worker(
    stream: UnixStream,
    jobs: Option<Arc<JobRuntime>>,
) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("broker-service-client".into())
        .spawn(move || {
            if let Err(error) = respond(stream, jobs.as_deref()) {
                eprintln!("broker service: client request failed: {error}");
            }
        })
}

fn join_worker(worker: JoinHandle<()>) {
    if worker.join().is_err() {
        eprintln!("broker service: client handler panicked");
    }
}
