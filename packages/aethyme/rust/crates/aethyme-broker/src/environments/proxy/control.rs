//! The authorized control endpoints.

use super::{
    Head, ProxyConfig, ensure_awake, respond, respond_json, route_snapshot_unavailable,
    touch_debounced,
};
use crate::environments::routes::etag;
use serde_json::json;
use std::io::{self, Read};
use std::net::TcpStream;

fn authorized(head: &Head, token: &str) -> bool {
    let Some(presented) = head
        .header("Authorization")
        .and_then(|value| value.strip_prefix("Bearer "))
    else {
        return false;
    };
    // Constant time over the expected length.
    presented.len() == token.len()
        && presented
            .bytes()
            .zip(token.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

pub(super) fn control_request(
    client: &mut TcpStream,
    config: &ProxyConfig,
    head: &Head,
    control: &str,
) -> io::Result<()> {
    match (
        head.method.as_str(),
        control.split_once('/').unwrap_or((control, "")),
    ) {
        ("GET", ("routes", "")) => {
            let routes = match config.routes() {
                Ok(routes) => routes,
                Err(reason) => return route_snapshot_unavailable(client, &reason),
            };
            let tag = etag(&routes);
            if head.header("If-None-Match") == Some(tag.as_str()) {
                return respond(
                    client,
                    "304 Not Modified",
                    "application/json",
                    &[("ETag", tag)],
                    b"",
                );
            }
            respond_json(
                client,
                "200 OK",
                json!({ "schema": "aethyme.env-routes/v1", "etag": tag, "routes": routes }),
                &[("ETag", tag.clone())],
            )
        }
        ("POST", ("wake", namespace)) => {
            if !authorized(head, &config.token) {
                return respond_json(
                    client,
                    "401 Unauthorized",
                    json!({"error": "missing or wrong bearer token"}),
                    &[],
                );
            }
            let routes = match config.routes() {
                Ok(routes) => routes,
                Err(reason) => return route_snapshot_unavailable(client, &reason),
            };
            let Some(route) = routes.iter().find(|r| r.namespace == namespace) else {
                return respond_json(
                    client,
                    "404 Not Found",
                    json!({"error": format!("no environment with namespace {namespace:?}")}),
                    &[],
                );
            };
            match ensure_awake(config, route) {
                Ok(()) => {
                    touch_debounced(&config.root, &route.env_id);
                    respond_json(
                        client,
                        "200 OK",
                        json!({"env_id": route.env_id, "state": "active"}),
                        &[],
                    )
                }
                Err(reason) => respond_json(
                    client,
                    "503 Service Unavailable",
                    json!({"env_id": route.env_id, "error": reason, "next_action": format!("aethyme env logs {}", route.env_id)}),
                    &[("Retry-After", "5".into())],
                ),
            }
        }
        _ => respond(
            client,
            "404 Not Found",
            "text/plain",
            &[],
            b"unknown control endpoint\n",
        ),
    }
}
