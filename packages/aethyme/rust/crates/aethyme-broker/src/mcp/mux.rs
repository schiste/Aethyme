//! Multiplexing several MCP clients over one upstream server.
//!
//! Pure bookkeeping, no I/O, so every rule is unit-tested:
//! - client request ids are rewritten to hub-unique numbers and mapped back
//!   per (client, original id), keeping the original id's type (number or
//!   string), so two clients may both use id 1; a client reusing an id that
//!   is still in flight gets an error for the second request;
//! - progress tokens are rewritten the same way and mapped back on
//!   `notifications/progress`;
//! - a client's `notifications/cancelled` is translated to the hub id;
//!   `notifications/initialized` and `notifications/roots/list_changed` from
//!   clients are swallowed (the hub initialized the upstream itself, without
//!   client capabilities);
//! - per-session state never crosses clients: `logging/setLevel` is answered
//!   by the hub and never forwarded, upstream `notifications/message` is
//!   dropped (a log line may carry another client's arguments), and resource
//!   subscriptions are reference-counted: the upstream is subscribed on the
//!   first client's `resources/subscribe` and unsubscribed on the last
//!   client's `resources/unsubscribe` (or disconnect), and
//!   `notifications/resources/updated` reaches only that URI's subscribers;
//! - other server notifications (`*/list_changed`, ...) reach every client;
//! - server-initiated requests other than `ping` (sampling, roots,
//!   elicitation, ...) are refused with method-not-found: the hub declared
//!   no client capabilities, and no request is ever routed to a client that
//!   did not send it;
//! - a disconnected client's requests are cancelled upstream and their late
//!   replies dropped;
//! - when the upstream dies, every in-flight request fails with a retryable
//!   error. Nothing is ever replayed.

use super::jsonrpc::{self, Kind};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

mod client_messages;
mod client_state;
mod departure;
mod forwarding;
mod routing;
mod upstream_messages;

use forwarding::{id_key, success};

pub type ClientId = u64;

/// The id the hub uses for its own `initialize`; other ids are above it.
pub const HUB_INITIALIZE_ID: u64 = 0;

/// JSON-RPC "method not found".
pub const METHOD_NOT_FOUND: i64 = -32601;

/// JSON-RPC "invalid request".
pub const INVALID_REQUEST: i64 = -32600;

/// Where a message goes.
#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    Upstream(Value),
    Client(ClientId, Value),
    Broadcast(Value),
}

/// What to do with a client request.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Forward this (rewritten) request to the upstream.
    Upstream(Value),
    /// Answer the client with this, without involving the upstream.
    Reply(Value),
}

#[derive(Debug)]
struct Pending {
    client: ClientId,
    original_id: Value,
    progress: Option<u64>,
    /// A first `resources/subscribe` for this URI: undone if it fails.
    subscribes: Option<String>,
}

/// Counts of messages the router refused or dropped.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Dropped {
    pub server_requests: u64,
    pub log_messages: u64,
    /// Server notifications outside the known list-changed set.
    pub notifications: u64,
    /// Re-subscriptions after a restart that the new process refused.
    pub failed_resubscribes: u64,
    /// Responses whose id the hub never forwarded (or already settled):
    /// including a server's answer to a notification.
    pub unmatched_responses: u64,
}

/// Server notifications every client of a key may see.
pub const BROADCAST_NOTIFICATIONS: &[&str] = &[
    "notifications/tools/list_changed",
    "notifications/prompts/list_changed",
    "notifications/resources/list_changed",
];

#[derive(Debug, Default)]
pub struct Router {
    next: u64,
    pending: HashMap<u64, Pending>,
    by_client: HashMap<(ClientId, String), u64>,
    per_client: HashMap<ClientId, usize>,
    progress: HashMap<u64, (ClientId, Value)>,
    /// URI -> subscribed clients.
    subscriptions: BTreeMap<String, BTreeSet<ClientId>>,
    /// Client -> requested log level (answered locally, never forwarded).
    log_levels: HashMap<ClientId, Value>,
    /// Hub id -> URI of a re-subscription sent after a restart.
    resubscribes: HashMap<u64, String>,
    pub dropped: Dropped,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(id: Value, method: &str) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": {}})
    }

    fn forwarded(action: Action) -> Value {
        match action {
            Action::Upstream(message) => message,
            Action::Reply(reply) => panic!("answered locally: {reply}"),
        }
    }

    fn replied(action: Action) -> Value {
        match action {
            Action::Reply(reply) => reply,
            Action::Upstream(message) => panic!("forwarded: {message}"),
        }
    }

    #[test]
    fn colliding_ids_from_two_clients_map_back_with_their_types() {
        let mut router = Router::new();
        let first = forwarded(router.client_request(1, request(json!(1), "tools/list")));
        let second = forwarded(router.client_request(2, request(json!(1), "tools/list")));
        let third = forwarded(router.client_request(2, request(json!("1"), "tools/list")));
        let ids: Vec<u64> = [&first, &second, &third]
            .iter()
            .map(|message| message["id"].as_u64().unwrap())
            .collect();
        assert!(ids[0] != ids[1] && ids[1] != ids[2] && ids[0] != ids[2]);
        assert!(ids.iter().all(|id| *id != HUB_INITIALIZE_ID));
        assert_eq!(router.client_in_flight(2), 2);
        let answer = |id: u64| json!({"jsonrpc": "2.0", "id": id, "result": {"n": id}});
        assert_eq!(
            router.upstream_message(answer(ids[2])),
            vec![Route::Client(
                2,
                json!({"jsonrpc": "2.0", "id": "1", "result": {"n": ids[2]}})
            )]
        );
        assert_eq!(
            router.upstream_message(answer(ids[0])),
            vec![Route::Client(
                1,
                json!({"jsonrpc": "2.0", "id": 1, "result": {"n": ids[0]}})
            )]
        );
        assert_eq!(router.in_flight(), 1);
        assert_eq!(router.client_in_flight(1), 0);
        assert!(router.upstream_message(answer(ids[0])).is_empty());
    }

    #[test]
    fn reusing_an_id_still_in_flight_is_refused() {
        let mut router = Router::new();
        forwarded(router.client_request(1, request(json!(5), "tools/call")));
        let refused = replied(router.client_request(1, request(json!(5), "tools/call")));
        assert_eq!(refused["error"]["code"], INVALID_REQUEST);
        assert_eq!(refused["id"], 5);
        forwarded(router.client_request(2, request(json!(5), "tools/call")));
    }

    #[test]
    fn progress_tokens_are_rewritten_and_mapped_back() {
        let mut router = Router::new();
        let sent = forwarded(router.client_request(
            7,
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                   "params": {"name": "x", "_meta": {"progressToken": "abc"}}}),
        ));
        let token = sent["params"]["_meta"]["progressToken"].as_u64().unwrap();
        let routed = router.upstream_message(json!({
            "jsonrpc": "2.0", "method": "notifications/progress",
            "params": {"progressToken": token, "progress": 1}
        }));
        assert_eq!(
            routed,
            vec![Route::Client(
                7,
                json!({"jsonrpc": "2.0", "method": "notifications/progress",
                       "params": {"progressToken": "abc", "progress": 1}})
            )]
        );
    }

    #[test]
    fn cancellation_is_translated_and_client_capability_notifications_swallowed() {
        let mut router = Router::new();
        let sent = forwarded(router.client_request(4, request(json!("req-9"), "tools/call")));
        let cancel = router
            .client_notification(
                4,
                json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                       "params": {"requestId": "req-9", "reason": "user"}}),
            )
            .unwrap();
        assert_eq!(cancel["params"]["requestId"], sent["id"]);
        assert!(
            router
                .client_notification(
                    5,
                    json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                           "params": {"requestId": "req-9"}}),
                )
                .is_none()
        );
        for method in [
            "notifications/initialized",
            "notifications/roots/list_changed",
        ] {
            assert!(
                router
                    .client_notification(4, json!({"jsonrpc": "2.0", "method": method}))
                    .is_none()
            );
        }
    }

    #[test]
    fn every_server_request_but_ping_is_refused_and_counted() {
        let mut router = Router::new();
        // Even with exactly one request in flight nothing reaches a client.
        forwarded(router.client_request(3, request(json!(1), "tools/call")));
        for method in ["sampling/createMessage", "roots/list", "elicitation/create"] {
            let routed = router.upstream_message(
                json!({"jsonrpc": "2.0", "id": 900, "method": method, "params": {}}),
            );
            assert!(
                matches!(&routed[..], [Route::Upstream(message)] if message["error"]["code"] == METHOD_NOT_FOUND),
                "{routed:?}"
            );
        }
        assert_eq!(router.dropped.server_requests, 3);
        let ping = router.upstream_message(json!({"jsonrpc": "2.0", "id": 5, "method": "ping"}));
        assert_eq!(
            ping,
            vec![Route::Upstream(
                json!({"jsonrpc": "2.0", "id": 5, "result": {}})
            )]
        );
    }

    #[test]
    fn logging_stays_per_client_and_log_lines_are_dropped() {
        let mut router = Router::new();
        let reply = replied(router.client_request(
            1,
            json!({"jsonrpc": "2.0", "id": 2, "method": "logging/setLevel", "params": {"level": "debug"}}),
        ));
        assert_eq!(reply, json!({"jsonrpc": "2.0", "id": 2, "result": {}}));
        assert_eq!(router.log_level(1), Some(&json!("debug")));
        assert!(
            router
                .upstream_message(json!({"jsonrpc": "2.0", "method": "notifications/message",
                                         "params": {"level": "info", "data": "secret args"}}))
                .is_empty()
        );
        assert_eq!(router.dropped.log_messages, 1);
        let changed = json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"});
        assert_eq!(
            router.upstream_message(changed.clone()),
            vec![Route::Broadcast(changed)]
        );
    }

    #[test]
    fn resource_subscriptions_are_reference_counted_and_updates_targeted() {
        let mut router = Router::new();
        let subscribe = |id: i64| json!({"jsonrpc": "2.0", "id": id, "method": "resources/subscribe", "params": {"uri": "file:///a"}});
        let unsubscribe = |id: i64| json!({"jsonrpc": "2.0", "id": id, "method": "resources/unsubscribe", "params": {"uri": "file:///a"}});
        let sent = forwarded(router.client_request(1, subscribe(1)));
        assert_eq!(sent["method"], "resources/subscribe");
        router.upstream_message(json!({"jsonrpc": "2.0", "id": sent["id"], "result": {}}));
        replied(router.client_request(2, subscribe(1)));
        let updated = json!({"jsonrpc": "2.0", "method": "notifications/resources/updated", "params": {"uri": "file:///a"}});
        assert_eq!(
            router.upstream_message(updated.clone()),
            vec![
                Route::Client(1, updated.clone()),
                Route::Client(2, updated.clone())
            ]
        );
        let elsewhere = json!({"jsonrpc": "2.0", "method": "notifications/resources/updated", "params": {"uri": "file:///b"}});
        assert!(router.upstream_message(elsewhere).is_empty());
        replied(router.client_request(1, unsubscribe(2)));
        assert_eq!(router.subscribers("file:///a"), vec![2]);
        let last = forwarded(router.client_request(2, unsubscribe(2)));
        assert_eq!(last["method"], "resources/unsubscribe");
        assert!(router.subscribers("file:///a").is_empty());
    }

    #[test]
    fn a_gone_client_is_cancelled_unsubscribed_and_its_late_replies_dropped() {
        let mut router = Router::new();
        let sent = forwarded(router.client_request(1, request(json!(1), "tools/call")));
        let kept = forwarded(router.client_request(2, request(json!(1), "tools/call")));
        forwarded(router.client_request(
            1,
            json!({"jsonrpc": "2.0", "id": 3, "method": "resources/subscribe", "params": {"uri": "file:///x"}}),
        ));
        let upstream = router.client_gone(1);
        let methods: Vec<&str> = upstream
            .iter()
            .map(|message| message["method"].as_str().unwrap())
            .collect();
        assert_eq!(
            methods,
            vec![
                "notifications/cancelled",
                "notifications/cancelled",
                "resources/unsubscribe"
            ]
        );
        assert_eq!(upstream[0]["params"]["requestId"], sent["id"]);
        assert!(
            router
                .upstream_message(json!({"jsonrpc": "2.0", "id": sent["id"], "result": {}}))
                .is_empty()
        );
        assert_eq!(
            router.upstream_message(json!({"jsonrpc": "2.0", "id": kept["id"], "result": {}})),
            vec![Route::Client(
                2,
                json!({"jsonrpc": "2.0", "id": 1, "result": {}})
            )]
        );
    }

    #[test]
    fn a_failed_first_subscribe_leaves_nobody_subscribed() {
        let mut router = Router::new();
        let sent = forwarded(router.client_request(
            1,
            json!({"jsonrpc": "2.0", "id": 1, "method": "resources/subscribe", "params": {"uri": "file:///a"}}),
        ));
        router.upstream_message(json!({"jsonrpc": "2.0", "id": sent["id"],
                                       "error": {"code": -32002, "message": "no"}}));
        assert!(router.subscribers("file:///a").is_empty());
        // The next client's subscribe reaches the upstream again.
        forwarded(router.client_request(
            2,
            json!({"jsonrpc": "2.0", "id": 1, "method": "resources/subscribe", "params": {"uri": "file:///a"}}),
        ));
    }

    #[test]
    fn subscriptions_survive_a_restart_and_a_refused_renewal_tells_their_clients() {
        let mut router = Router::new();
        for (client, uri) in [(1, "file:///a"), (2, "file:///a"), (2, "file:///b")] {
            let action = router.client_request(
                client,
                json!({"jsonrpc": "2.0", "id": 9, "method": "resources/subscribe", "params": {"uri": uri}}),
            );
            if let Action::Upstream(sent) = action {
                router.upstream_message(json!({"jsonrpc": "2.0", "id": sent["id"], "result": {}}));
            }
        }
        router.fail_all("restart");
        let renewals = router.resubscribe();
        assert_eq!(renewals.len(), 2);
        let ids: Vec<u64> = renewals
            .iter()
            .map(|renewal| renewal["id"].as_u64().unwrap())
            .collect();
        // file:///a accepted, file:///b refused.
        assert!(
            router
                .upstream_message(json!({"jsonrpc": "2.0", "id": ids[0], "result": {}}))
                .is_empty()
        );
        let routes = router.upstream_message(
            json!({"jsonrpc": "2.0", "id": ids[1], "error": {"code": -32002, "message": "gone"}}),
        );
        assert_eq!(
            routes,
            vec![Route::Client(
                2,
                json!({"jsonrpc": "2.0", "method": "notifications/resources/list_changed"})
            )]
        );
        assert_eq!(router.dropped.failed_resubscribes, 1);
        assert_eq!(router.subscribers("file:///a"), vec![1, 2]);
        assert!(router.subscribers("file:///b").is_empty());
    }

    #[test]
    fn unknown_server_notifications_are_not_shared() {
        let mut router = Router::new();
        assert!(
            router
                .upstream_message(
                    json!({"jsonrpc": "2.0", "method": "notifications/custom/state", "params": {}})
                )
                .is_empty()
        );
        assert_eq!(router.dropped.notifications, 1);
        let prompts = json!({"jsonrpc": "2.0", "method": "notifications/prompts/list_changed"});
        assert_eq!(
            router.upstream_message(prompts.clone()),
            vec![Route::Broadcast(prompts)]
        );
    }

    #[test]
    fn an_upstream_crash_fails_every_request_retryably() {
        let mut router = Router::new();
        forwarded(router.client_request(1, request(json!("a"), "tools/call")));
        forwarded(router.client_request(2, request(json!(2), "tools/call")));
        let failed = router.fail_all("the upstream server exited; retry");
        assert_eq!(failed.len(), 2);
        assert_eq!(failed[0].0, 1);
        assert_eq!(failed[0].1["id"], "a");
        assert_eq!(failed[0].1["error"]["code"], jsonrpc::RETRYABLE);
        assert_eq!(failed[1].1["error"]["data"]["retryable"], true);
        assert_eq!(router.in_flight(), 0);
        assert_eq!(router.client_in_flight(1), 0);
    }

    #[test]
    fn an_unforwarded_response_is_dropped_and_counted_never_routed() {
        let mut router = Router::new();
        // Id 0 belongs to the hub's own initialize; no client request has it.
        let error = json!({"id": 0, "error": {"code": METHOD_NOT_FOUND, "message": "no"}});
        assert!(router.upstream_message(error).is_empty());
        assert!(
            router
                .upstream_message(json!({"jsonrpc": "2.0", "id": "x", "result": {}}))
                .is_empty()
        );
        assert_eq!(router.dropped.unmatched_responses, 2);
        // A real request still maps back afterwards.
        let Action::Upstream(forwarded) = router.client_request(7, request(json!(0), "tools/list"))
        else {
            panic!("forwarded")
        };
        let hub_id = forwarded["id"].as_u64().unwrap();
        assert_ne!(hub_id, HUB_INITIALIZE_ID);
        let routes = router.upstream_message(json!({"jsonrpc": "2.0", "id": hub_id, "result": {}}));
        assert!(matches!(&routes[..], [Route::Client(7, reply)] if reply["id"] == 0));
        assert_eq!(router.dropped.unmatched_responses, 2);
    }
}
