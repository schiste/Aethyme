//! Starting the proxy inside the supervisor.

use super::PROXY_BIND_ATTEMPTS;
use crate::environments::logs::environments_directory;

/// Start the wake-on-request proxy on loopback in this (supervisor)
/// process. A port already in use is logged, not fatal: everything except
/// wake on request keeps working.
///
/// Returns whether the caller is done with it: `false` only while the port
/// is busy and worth another try on the next tick.
pub(super) fn start_proxy() -> bool {
    static BUSY_ATTEMPTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let (Some(root), Ok(store_path), Ok(host_db)) = (
        environments_directory(),
        super::super::store::default_store_path(),
        crate::resources::default_host_resource_db_path(),
    ) else {
        eprintln!("warning: aethyme env proxy not started: host state unavailable");
        return true;
    };
    let token = match super::super::proxy::ensure_token(&root) {
        Ok(token) => token,
        Err(error) => {
            eprintln!("warning: aethyme env proxy not started: token: {error}");
            return true;
        }
    };
    let port = super::super::proxy::proxy_port();
    let listener = match std::net::TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => listener,
        Err(error) => {
            let attempt = BUSY_ATTEMPTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            let retry =
                error.kind() == std::io::ErrorKind::AddrInUse && attempt < PROXY_BIND_ATTEMPTS;
            eprintln!(
                "warning: aethyme env proxy not started on 127.0.0.1:{port}: {error}{}",
                if retry {
                    "; trying again next tick"
                } else {
                    ""
                }
            );
            return !retry;
        }
    };
    let config = std::sync::Arc::new(super::super::proxy::ProxyConfig {
        root,
        store_path,
        host_db,
        token,
        holder_pid: Some(std::process::id()),
    });
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    std::thread::spawn(move || {
        crate::warn_unrecorded(
            "serve the environment proxy",
            super::super::proxy::serve(listener, config, stop),
        );
    });
    true
}
