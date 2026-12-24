//! Handling one client connection.

use super::{
    CONTROL_PREFIX, ProxyConfig, Target, UPSTREAM_ATTEMPTS, Upstream, control_request,
    ensure_awake, forward_url, open_upstream, path_target_unavailable, read_head, respond,
    respond_json, route_snapshot_unavailable, serve_static, splice, target, touch_debounced,
};
use crate::environments::routes::lookup;
use serde_json::json;
use std::io::{self};
use std::net::TcpStream;
use std::time::Duration;

pub(super) fn handle(mut client: TcpStream, config: &ProxyConfig) -> io::Result<()> {
    client.set_read_timeout(Some(Duration::from_secs(30)))?;
    let Some(head) = read_head(&mut client)? else {
        return Ok(());
    };
    if let Some(control) = head.path.strip_prefix(CONTROL_PREFIX) {
        return control_request(&mut client, config, &head, control);
    }
    let host = head.header("Host").unwrap_or_default().to_string();
    let routes = match config.routes() {
        Ok(routes) => routes,
        Err(reason) => return route_snapshot_unavailable(&mut client, &reason),
    };
    let Some(host_route) = lookup(&routes, &host).cloned() else {
        return respond(
            &mut client,
            "404 Not Found",
            "text/plain; charset=utf-8",
            &[],
            format!("no environment route for {host:?}; see `aethyme env routes`\n").as_bytes(),
        );
    };
    let route = match target(&routes, &host_route, &head.path) {
        Ok(Target::Route(route)) => route,
        Ok(Target::Url(url)) => {
            touch_debounced(&config.root, &host_route.env_id);
            return forward_url(client, &head, &url);
        }
        Err(reason) => return path_target_unavailable(&mut client, &host_route, &reason),
    };
    // A redeploy can stop the upstream at any point below, between this check
    // and the upstream's first response byte. Each lost attempt starts again
    // here, where the request is held until the environment has settled.
    let mut route = route;
    let mut attempt = 1;
    loop {
        if let Err(reason) = ensure_awake(config, &route) {
            return respond_json(
                &mut client,
                "503 Service Unavailable",
                json!({
                    "env_id": route.env_id,
                    "component": route.component,
                    "error": reason,
                    "next_action": format!("aethyme env logs {}", route.env_id),
                }),
                &[("Retry-After", "5".into())],
            );
        }
        // Re-read just before connecting: waking or a blue/green flip may have
        // changed the selected slot and its upstream.
        let routes = match config.routes() {
            Ok(routes) => routes,
            Err(reason) => return route_snapshot_unavailable(&mut client, &reason),
        };
        let Some(host_route) = lookup(&routes, &host).cloned() else {
            return respond(
                &mut client,
                "503 Service Unavailable",
                "text/plain",
                &[],
                b"route vanished\n",
            );
        };
        route = match target(&routes, &host_route, &head.path) {
            Ok(Target::Route(route)) => route,
            Ok(Target::Url(url)) => return forward_url(client, &head, &url),
            Err(reason) => return path_target_unavailable(&mut client, &host_route, &reason),
        };
        touch_debounced(&config.root, &route.env_id);
        if host_route.env_id != route.env_id {
            touch_debounced(&config.root, &host_route.env_id);
        }
        if let Some(directory) = &route.static_dir {
            return serve_static(&mut client, &head, directory, route.spa_fallback);
        }
        let Some(port) = route.upstream else {
            if attempt < UPSTREAM_ATTEMPTS {
                attempt += 1;
                continue;
            }
            return respond(
                &mut client,
                "503 Service Unavailable",
                "text/plain",
                &[("Retry-After", "5".into())],
                b"environment is not active\n",
            );
        };
        match open_upstream(port, &head)? {
            Upstream::Ready(upstream) => {
                client.set_read_timeout(None)?;
                return splice(client, upstream);
            }
            Upstream::Lost(_) if attempt < UPSTREAM_ATTEMPTS => attempt += 1,
            Upstream::Lost(error) => return Err(error),
        }
    }
}
