//! Coverage for a task class.

use super::*;

pub(in crate::store::redb::graph_store) fn generic_entrypoint_term(term: &str) -> bool {
    matches!(
        symbol_index_key(term).as_str(),
        "entrypoint"
            | "entrypoints"
            | "route"
            | "routes"
            | "endpoint"
            | "endpoints"
            | "handler"
            | "handlers"
            | "worker"
            | "workers"
            | "proxy"
            | "proxies"
            | "webhook"
            | "webhooks"
            | "cli"
            | "job"
            | "jobs"
            | "ingress"
            | "surface"
            | "surfaces"
    )
}

pub(in crate::store::redb::graph_store) fn generic_surface_term(term: &str) -> bool {
    generic_entrypoint_term(term)
        || matches!(
            symbol_index_key(term).as_str(),
            "middleware"
                | "middlewares"
                | "credential"
                | "credentials"
                | "auth"
                | "authorization"
                | "test"
                | "tests"
                | "behavior"
                | "queue"
                | "queues"
        )
}

pub(in crate::store::redb::graph_store) fn generic_credential_term(term: &str) -> bool {
    matches!(
        symbol_index_key(term).as_str(),
        "auth"
            | "authorize"
            | "authorization"
            | "credential"
            | "credentials"
            | "token"
            | "tokens"
            | "jwt"
            | "apikey"
            | "api"
            | "key"
            | "keys"
            | "session"
            | "sessions"
            | "middleware"
            | "route"
            | "routes"
    )
}
