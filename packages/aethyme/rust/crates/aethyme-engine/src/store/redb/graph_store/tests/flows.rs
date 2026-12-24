//! Surface-flow queries: which steps, tests and subsystems a query reaches.

use super::api::{AUTH, PROXY, SERVER, file_id, graph, surface};
use super::*;
use crate::model::surface::SurfaceKind;

fn steps(chain: &FlowChain) -> Vec<(EdgeKind, String, String)> {
    let mut steps = chain
        .steps
        .iter()
        .map(|step| {
            (
                step.edge_kind.clone(),
                step.from.id.clone(),
                step.to.id.clone(),
            )
        })
        .collect::<Vec<_>>();
    steps.sort();
    steps
}

#[test]
fn middleware_chain_covers_the_route_and_its_file() {
    let g = graph();
    let store = GraphStore::open_read_only(g.root()).unwrap();
    let chain = store.middleware_chain_for_route(&g.route).unwrap();
    assert_eq!(
        chain.roots.iter().map(|n| &n.id).collect::<Vec<_>>(),
        [&g.route]
    );
    assert_eq!(
        steps(&chain),
        [
            (
                EdgeKind::InstallsMiddleware,
                file_id(SERVER),
                g.middleware.clone()
            ),
            (
                EdgeKind::InstallsMiddleware,
                g.route.clone(),
                g.middleware.clone()
            ),
        ]
    );
    for empty in ["", "   ", "no-such-thing-anywhere"] {
        let chain = store.middleware_chain_for_route(empty).unwrap();
        assert!(
            chain.roots.is_empty() && chain.steps.is_empty(),
            "{empty:?}"
        );
    }
    let by_path = store.middleware_chain_for_route(SERVER).unwrap();
    assert!(by_path.roots.iter().any(|node| node.id == file_id(SERVER)));
    assert!(by_path.roots.len() <= 8);
}

#[test]
fn forwarding_chain_follows_a_cycle_once_and_stops_at_its_depth() {
    let g = graph();
    let store = GraphStore::open_read_only(g.root()).unwrap();
    let chain = store.forwarding_chain_for_surface(&g.route).unwrap();
    assert_eq!(
        steps(&chain),
        [
            (EdgeKind::ForwardsTo, g.proxy.clone(), g.worker.clone()),
            (EdgeKind::ForwardsTo, g.route.clone(), g.proxy.clone()),
            (EdgeKind::ForwardsTo, g.worker.clone(), g.route.clone()),
            (
                EdgeKind::RewritesHeader,
                g.proxy.clone(),
                g.credential.clone()
            ),
        ]
    );
    drop(store);

    // Seven hops in a line, and a fan wider than the step budget.
    let temp = tempfile::tempdir().unwrap();
    let store = GraphStore::open(temp.path()).unwrap();
    let mut session = store.begin_index().unwrap();
    let hop = |n: usize| surface(SurfaceKind::ProxySurface, PROXY, &format!("hop{n:02}"));
    let hub = surface(SurfaceKind::ProxySurface, AUTH, "hub");
    insert_surface(&mut session, &hub).unwrap();
    for n in 0..8 {
        insert_surface(&mut session, &hop(n)).unwrap();
    }
    for n in 0..7 {
        let edge = Edge::new(
            hop(n).id,
            hop(n + 1).id,
            EdgeKind::ForwardsTo,
            900,
            "fixture",
        );
        insert_edge(&mut session, &edge).unwrap();
    }
    for n in 0..40 {
        let leaf = surface(SurfaceKind::WorkerSurface, AUTH, &format!("leaf{n:02}"));
        insert_surface(&mut session, &leaf).unwrap();
        let edge = Edge::new(
            hub.id.clone(),
            leaf.id,
            EdgeKind::ForwardsTo,
            900,
            "fixture",
        );
        insert_edge(&mut session, &edge).unwrap();
    }
    session.commit().unwrap();
    let line = store.forwarding_chain_for_surface(&hop(0).id).unwrap();
    assert_eq!(line.steps.len(), 4);
    let fan = store.forwarding_chain_for_surface(&hub.id).unwrap();
    assert_eq!(fan.steps.len(), 32);
}

#[test]
fn behavior_tests_are_found_from_the_surface_and_from_its_file() {
    let g = graph();
    let store = GraphStore::open_read_only(g.root()).unwrap();
    let tests = |id: &str| {
        store
            .tests_for_surface_or_symbol(id)
            .unwrap()
            .into_iter()
            .map(|node| node.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(tests(&g.route), std::slice::from_ref(&g.behavior));
    assert_eq!(tests(&g.check), Vec::<String>::new());
}

#[test]
fn ranked_candidates_stay_inside_their_node_kinds() {
    let g = graph();
    let store = GraphStore::open_read_only(g.root()).unwrap();
    for empty in [&[][..], &["x"][..]] {
        assert!(store.entrypoints_for_task(empty).unwrap().is_empty());
        assert!(store.subsystems_matching(empty).unwrap().is_empty());
    }

    let entrypoints = store.entrypoints_for_task(&["route"]).unwrap();
    assert!(entrypoints.iter().any(|c| c.node.id == g.route));
    assert!(entrypoints.iter().all(|c| {
        !matches!(
            c.node.kind,
            StoredNodeKind::Function | StoredNodeKind::Class
        )
    }));
    assert!(
        entrypoints
            .windows(2)
            .all(|pair| pair[0].rank >= pair[1].rank)
    );

    let credentials = store.credential_flow_candidates(&["token"]).unwrap();
    let issue = credentials
        .iter()
        .find(|c| c.node.id == g.credential)
        .unwrap();
    assert_eq!(issue.matched_tokens, ["token"]);
    assert!(issue.relation_kinds.contains(&EdgeKind::IssuesCredential));

    let paths = store
        .surface_paths_for_behavior(&["login", "credential"])
        .unwrap();
    let server = paths.iter().find(|p| p.path == SERVER).unwrap();
    let mut surfaces = server
        .surfaces
        .iter()
        .map(|n| n.id.clone())
        .collect::<Vec<_>>();
    surfaces.sort();
    assert_eq!(surfaces, [g.middleware.clone(), g.route.clone()]);
    assert!(paths.windows(2).all(|pair| pair[0].rank >= pair[1].rank));

    let subsystems = store.subsystems_matching(&["login"]).unwrap();
    let src = subsystems.iter().find(|s| s.path_prefix == "src").unwrap();
    assert_eq!(src.id.as_deref(), Some("area:Repo:src"));
    assert_eq!(src.matched_tokens, ["login"]);
    assert!(src.nodes.len() <= 6);
}

#[test]
fn task_class_coverage_names_what_the_graph_is_missing() {
    let g = graph();
    let store = GraphStore::open_read_only(g.root()).unwrap();
    let full = store
        .coverage_for_task_class("auth route config usage")
        .unwrap();
    assert_eq!(full.missing, Vec::<String>::new());
    for token in [
        "auth",
        "credential",
        "webhook",
        "entrypoint",
        "middleware",
        "test",
    ] {
        assert!(full.tokens.iter().any(|t| t == token), "{token}");
    }
    assert!(full.tests.iter().any(|node| node.id == g.behavior));

    let temp = tempfile::tempdir().unwrap();
    let empty = GraphStore::open(temp.path()).unwrap();
    let none = empty.coverage_for_task_class("token").unwrap();
    assert_eq!(
        none.missing,
        [
            "entrypoints",
            "surface_paths",
            "credential_flows",
            "behavior_tests"
        ]
    );
    let unrelated = empty.coverage_for_task_class("widgets").unwrap();
    assert_eq!(
        unrelated.missing,
        ["entrypoints", "surface_paths", "behavior_tests"]
    );
}
