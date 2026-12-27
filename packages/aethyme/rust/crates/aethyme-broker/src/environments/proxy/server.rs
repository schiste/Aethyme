//! Proxy configuration and the accept loop.

use super::{ProxyConfig, handle};
use crate::environments::lifecycle::Lifecycle;
use crate::environments::routes::{Route, route_table};
use crate::environments::store::EnvironmentStore;
use crate::resources::HostResourceCoordinator;
use std::io::{self};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

impl ProxyConfig {
    pub(super) fn routes(&self) -> Result<Vec<Route>, String> {
        match EnvironmentStore::open_read_only(&self.store_path) {
            Ok(Some(store)) => route_table(&store, &self.root).map_err(|error| error.to_string()),
            Ok(None) => Ok(Vec::new()),
            Err(error) => Err(error.to_string()),
        }
    }

    pub(super) fn lifecycle(&self) -> Result<Lifecycle, String> {
        Ok(Lifecycle {
            store: EnvironmentStore::open(&self.store_path).map_err(|e| e.to_string())?,
            coordinator: HostResourceCoordinator::open(&self.host_db).map_err(|e| e.to_string())?,
            root: self.root.clone(),
            holder_pid: self.holder_pid,
            hook_timeout: super::super::exec::DEFAULT_HOOK_TIMEOUT,
            actor: "proxy".into(),
        })
    }
}

/// Accept connections until `stop` is set. Each connection gets a thread.
pub fn serve(
    listener: TcpListener,
    config: Arc<ProxyConfig>,
    stop: Arc<AtomicBool>,
) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                // Accepted sockets inherit the listener's non-blocking mode on
                // macOS; handlers read and copy with blocking I/O.
                if let Err(error) = stream.set_nonblocking(false) {
                    crate::warn_unrecorded(
                        "make a proxied connection blocking",
                        Err::<(), _>(error),
                    );
                    continue;
                }
                let config = config.clone();
                std::thread::spawn(move || {
                    crate::warn_unrecorded("serve a proxied connection", handle(stream, &config));
                });
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
