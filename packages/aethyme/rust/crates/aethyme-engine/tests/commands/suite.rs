//! Command-line behaviour of the engine CLI and of the graph-backed router
//! front ends that live in the engine library. Each test builds one small
//! indexed repository and runs many commands against it.

#[path = "fixture.rs"]
mod fixture;

#[path = "daemon.rs"]
mod daemon;
#[path = "engine_graph.rs"]
mod engine_graph;
#[path = "engine_map.rs"]
mod engine_map;
#[path = "router.rs"]
mod router;
#[path = "router_map.rs"]
mod router_map;
#[path = "verify_targets.rs"]
mod verify_targets;
