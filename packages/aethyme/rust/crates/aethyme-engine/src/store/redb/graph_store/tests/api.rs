//! The public query API over a hand-built graph: both handles must answer
//! alike, and each query must answer with exactly the rows the graph holds.

use super::*;
use crate::model::area::AreaNode;
use crate::model::surface::{SurfaceKind, SurfaceNode};

pub(super) const SERVER: &str = "src/api/server.ts";
pub(super) const AUTH: &str = "src/api/auth.ts";
pub(super) const PROXY: &str = "src/worker/proxy.ts";
pub(super) const TEST: &str = "tests/test_login.ts";

/// Every surface kind with the id prefix the store recognises it by.
const KINDS: [(SurfaceKind, StoredNodeKind); 10] = [
    (
        SurfaceKind::BehaviorTestSurface,
        StoredNodeKind::BehaviorTestSurface,
    ),
    (SurfaceKind::CliSurface, StoredNodeKind::CliSurface),
    (
        SurfaceKind::CredentialOperation,
        StoredNodeKind::CredentialOperation,
    ),
    (SurfaceKind::JobSurface, StoredNodeKind::JobSurface),
    (
        SurfaceKind::MiddlewareInstallation,
        StoredNodeKind::MiddlewareInstallation,
    ),
    (SurfaceKind::ProxySurface, StoredNodeKind::ProxySurface),
    (SurfaceKind::QueueSurface, StoredNodeKind::QueueSurface),
    (SurfaceKind::RouteSurface, StoredNodeKind::RouteSurface),
    (SurfaceKind::WebhookSurface, StoredNodeKind::WebhookSurface),
    (SurfaceKind::WorkerSurface, StoredNodeKind::WorkerSurface),
];

fn area(path: &str) -> AreaNode {
    AreaNode::new("Repo", path, false)
}

fn file(path: &str) -> FileNode {
    let top = path.split('/').next().unwrap();
    FileNode::new(
        "Repo",
        path,
        Some("typescript".into()),
        FileRole::Source,
        10,
        100,
        false,
        Some(area(top).id),
    )
}

pub(super) fn surface(kind: SurfaceKind, path: &str, name: &str) -> SurfaceNode {
    let owner = file(path);
    SurfaceNode {
        id: InternedStr::from(format!("{}:Repo:{path}:{name}", kind.label())),
        kind,
        name: InternedStr::from(name),
        file_id: InternedStr::from(owner.id),
        file_path: InternedStr::from(path),
        area_id: owner.area_id.map(InternedStr::from),
        language: InternedStr::from("typescript"),
        line: 3,
        detail: InternedStr::from(name),
        metadata: BTreeMap::new(),
    }
}

pub(super) struct Graph {
    pub(super) temp: tempfile::TempDir,
    pub(super) route: String,
    pub(super) middleware: String,
    pub(super) credential: String,
    pub(super) proxy: String,
    pub(super) worker: String,
    pub(super) behavior: String,
    pub(super) login: String,
    pub(super) check: String,
    pub(super) class: String,
    pub(super) doc: String,
    pub(super) config: String,
    pub(super) unresolved: String,
}

impl Graph {
    pub(super) fn root(&self) -> &Path {
        self.temp.path()
    }
}

pub(super) fn file_id(path: &str) -> String {
    format!("file:Repo:{path}")
}

pub(super) fn graph() -> Graph {
    let temp = tempfile::tempdir().unwrap();
    let store = GraphStore::open(temp.path()).unwrap();
    let mut session = store.begin_index().unwrap();
    insert_repository(&mut session, &RepositoryNode::new("Repo", "/repo")).unwrap();
    for path in ["src", "tests", "src/api"] {
        insert_area(&mut session, &area(path)).unwrap();
        insert_directory(&mut session, &sample_directory("Repo", path, None)).unwrap();
    }
    for path in [SERVER, AUTH, PROXY, TEST] {
        insert_file(&mut session, &file(path)).unwrap();
    }
    let login = sample_function(&file(SERVER), "handleLogin", None);
    let check = sample_function(&file(AUTH), "checkToken", None);
    let class = sample_class(&file(AUTH), "SessionStore");
    insert_function(&mut session, &login).unwrap();
    insert_function(&mut session, &check).unwrap();
    insert_class(&mut session, &class).unwrap();

    let route = surface(SurfaceKind::RouteSurface, SERVER, "postLogin");
    let middleware = surface(SurfaceKind::MiddlewareInstallation, SERVER, "requireAuth");
    let credential = surface(SurfaceKind::CredentialOperation, AUTH, "issueSessionToken");
    let proxy = surface(SurfaceKind::ProxySurface, PROXY, "forwardLogin");
    let worker = surface(SurfaceKind::WorkerSurface, PROXY, "loginWorker");
    let behavior = surface(
        SurfaceKind::BehaviorTestSurface,
        TEST,
        "loginRejectsBadToken",
    );
    for node in [&route, &middleware, &credential, &proxy, &worker, &behavior] {
        insert_surface(&mut session, node).unwrap();
    }
    let unresolved = sample_unresolved(&file(SERVER), "missingSdk");
    insert_unresolved(&mut session, &unresolved).unwrap();
    let doc = DocNode::new(
        "Repo",
        &file_id("docs/login.md"),
        "docs/login.md",
        "Login",
        "markdown",
        None,
    );
    let config = ConfigNode::new(
        "Repo",
        &file_id("src/api.json"),
        "src/api.json",
        "json",
        None,
    );
    insert_doc(&mut session, &doc).unwrap();
    insert_config(&mut session, &config).unwrap();

    let id = |value: &InternedStr| value.to_string();
    let edges = [
        (file_id(SERVER), id(&route.id), EdgeKind::Exposes),
        (
            id(&route.id),
            id(&middleware.id),
            EdgeKind::InstallsMiddleware,
        ),
        (
            file_id(SERVER),
            id(&middleware.id),
            EdgeKind::InstallsMiddleware,
        ),
        (id(&route.id), id(&proxy.id), EdgeKind::ForwardsTo),
        (id(&proxy.id), id(&worker.id), EdgeKind::ForwardsTo),
        (id(&worker.id), id(&route.id), EdgeKind::ForwardsTo),
        (id(&proxy.id), id(&credential.id), EdgeKind::RewritesHeader),
        (
            id(&middleware.id),
            id(&check.id),
            EdgeKind::ValidatesCredential,
        ),
        (
            id(&credential.id),
            id(&class.id),
            EdgeKind::IssuesCredential,
        ),
        (id(&route.id), id(&behavior.id), EdgeKind::TestedBy),
        (id(&login.id), id(&check.id), EdgeKind::Calls),
        (file_id(SERVER), file_id(AUTH), EdgeKind::Imports),
        (file_id(SERVER), id(&login.id), EdgeKind::Defines),
        (doc.id.clone(), id(&login.id), EdgeKind::Documents),
        (config.id.clone(), file_id(SERVER), EdgeKind::EntrypointFor),
        (config.id.clone(), id(&login.id), EdgeKind::Configures),
        (file_id(AUTH), file_id(PROXY), EdgeKind::References),
        (file_id(SERVER), file_id(AUTH), EdgeKind::EntrypointFor),
    ];
    for (from, to, kind) in edges {
        insert_edge(&mut session, &Edge::new(from, to, kind, 900, "fixture")).unwrap();
    }
    for (scope, level, reason) in [
        ("src", RiskLevel::Low, "broad"),
        ("src/api", RiskLevel::High, "auth code"),
        (AUTH, RiskLevel::Medium, "token handling"),
    ] {
        insert_risk(
            &mut session,
            &RiskFlag::new(scope, RiskArea::Auth, level, reason),
        )
        .unwrap();
    }
    session.commit().unwrap();
    store
        .set_repo_metadata(&RepoMetadata {
            root_path: "/repo".into(),
            commit_hash: Some("abc123".into()),
            indexed_at_unix: 1,
            file_count: 4,
            languages: vec!["typescript".into()],
        })
        .unwrap();
    drop(store);
    Graph {
        route: route.id.to_string(),
        middleware: middleware.id.to_string(),
        credential: credential.id.to_string(),
        proxy: proxy.id.to_string(),
        worker: worker.id.to_string(),
        behavior: behavior.id.to_string(),
        login: login.id.to_string(),
        check: check.id.to_string(),
        class: class.id.to_string(),
        doc: doc.id,
        config: config.id,
        unresolved: unresolved.id.to_string(),
        temp,
    }
}

/// Every public query, rendered, so the two handles can be compared.
macro_rules! every_answer {
    ($store:expr, $g:expr) => {{
        let s = $store;
        let g = $g;
        let tokens = ["login", "token", "route"];
        let mut out = vec![
            format!("{:?}", s.repo_metadata().unwrap()),
            format!("{:?}", s.list_areas(None).unwrap()),
            format!("{:?}", s.edges_from(&file_id(SERVER)).unwrap()),
            format!("{:?}", s.edges_to(&g.login).unwrap()),
            format!("{:?}", edge_count_from(s.db()).unwrap()),
            format!("{:?}", all_edges_from(s.db()).unwrap()),
            format!("{:?}", s.node_display(&g.route).unwrap()),
            format!("{:?}", s.area_for_node(&g.login).unwrap()),
            format!("{:?}", s.children(&file_id(SERVER), None).unwrap()),
            format!("{:?}", s.parents(&g.login, None).unwrap()),
            format!("{:?}", s.get_node(&g.class).unwrap()),
            format!("{:?}", s.get_nodes(&[&g.login, &g.check]).unwrap()),
            format!("{:?}", s.function_ids_for_path(SERVER, 5).unwrap()),
            format!("{:?}", s.node_ids_for_path(SERVER, 50).unwrap()),
            format!("{:?}", s.resolve_file_path(SERVER).unwrap()),
            format!(
                "{:?}",
                s.relation_view(&g.login, GraphRelation::Callees).unwrap()
            ),
            format!("{:?}", s.docs_for(&g.login).unwrap()),
            format!("{:?}", s.configs_for(&g.login).unwrap()),
            format!("{:?}", s.risk_for_node_or_path(AUTH).unwrap()),
            format!("{:?}", s.subsystems_matching(&tokens).unwrap()),
            format!("{:?}", s.tests_for_surface_or_symbol(&g.route).unwrap()),
            format!("{:?}", s.surface_paths_for_behavior(&tokens).unwrap()),
            format!("{:?}", s.credential_flow_candidates(&tokens).unwrap()),
            format!("{:?}", s.entrypoints_for_task(&tokens).unwrap()),
            format!("{:?}", s.find_symbols("handleLogin", None).unwrap()),
            format!("{:?}", s.symbols_matching("login").unwrap()),
            format!(
                "{:?}",
                s.symbols_matching_with("login", SymbolMatchOptions::default())
                    .unwrap()
            ),
            format!("{:?}", s.task_anchor_candidates(&tokens, 20).unwrap()),
            format!(
                "{:?}",
                s.usage_boundary_candidates("src", None, 20).unwrap()
            ),
            format!("{:?}", s.functions_under_path("src").unwrap()),
            format!("{:?}", s.nodes_under_path("src/api").unwrap()),
            format!(
                "{:?}",
                s.neighbors(&g.route, NeighborDirection::Outgoing, None)
                    .unwrap()
            ),
            format!(
                "{:?}",
                s.neighbors_limited(&g.route, NeighborDirection::Outgoing, None, 2)
                    .unwrap()
            ),
            format!("{:?}", s.middleware_chain_for_route(&g.route).unwrap()),
            format!("{:?}", s.forwarding_chain_for_surface(&g.route).unwrap()),
            format!(
                "{:?}",
                s.coverage_for_task_class("auth route config usage")
                    .unwrap()
            ),
        ];
        out.push(format!("{:?}", s.overview(5, 5, 5).unwrap()));
        out.push(format!(
            "{:?}",
            s.overview_v2(OverviewV2Limits::default()).unwrap()
        ));
        out
    }};
}

#[test]
fn writable_and_read_only_handles_answer_every_query_alike() {
    let g = graph();
    let writable = every_answer!(&GraphStore::open(g.root()).unwrap(), &g);
    let read_only = every_answer!(&GraphStore::open_read_only(g.root()).unwrap(), &g);
    assert_eq!(writable.len(), read_only.len());
    for (index, (left, right)) in writable.iter().zip(&read_only).enumerate() {
        assert_eq!(left, right, "query number {index}");
        assert!(
            !["[]", "None"].contains(&left.as_str()),
            "query number {index} is empty"
        );
    }
}

#[test]
fn adjacency_and_node_queries_return_the_stored_rows() {
    let g = graph();
    let store = GraphStore::open_read_only(g.root()).unwrap();
    assert_eq!(edge_count_from(store.db()).unwrap(), 18);
    assert_eq!(all_edges_from(store.db()).unwrap().len(), 18);

    let outgoing = store
        .neighbors(&g.route, NeighborDirection::Outgoing, None)
        .unwrap();
    let mut kinds = outgoing
        .iter()
        .map(|row| row.kind.clone())
        .collect::<Vec<_>>();
    kinds.sort();
    assert_eq!(
        kinds,
        [
            EdgeKind::ForwardsTo,
            EdgeKind::InstallsMiddleware,
            EdgeKind::TestedBy
        ]
    );
    let only = store
        .neighbors(
            &g.route,
            NeighborDirection::Outgoing,
            Some(EdgeKind::TestedBy),
        )
        .unwrap();
    assert_eq!(only.len(), 1);
    assert_eq!(only[0].other, g.behavior.as_str());

    let bounded = store
        .neighbors_limited(&g.route, NeighborDirection::Outgoing, None, 2)
        .unwrap();
    assert_eq!(
        (
            bounded.records.len(),
            bounded.raw_rows_scanned,
            bounded.truncated
        ),
        (2, 2, true)
    );
    let none = store
        .neighbors_limited(&g.route, NeighborDirection::Outgoing, None, 0)
        .unwrap();
    assert!(none.records.is_empty());

    assert_eq!(
        store.area_for_node(&g.check).unwrap().as_deref(),
        Some("area:Repo:src")
    );
    assert_eq!(
        store.area_for_node(SERVER).unwrap().as_deref(),
        Some("area:Repo:src")
    );
    assert_eq!(store.area_for_node("absent").unwrap(), None);
    for (id, area) in [
        ("repo:Repo", None),
        ("dir:Repo:src", None),
        ("area:Repo:tests", Some("area:Repo:tests")),
        (g.class.as_str(), Some("area:Repo:src")),
        (g.doc.as_str(), None),
        (g.config.as_str(), None),
        (g.route.as_str(), Some("area:Repo:src")),
        (g.unresolved.as_str(), Some("area:Repo:src")),
    ] {
        assert_eq!(store.area_for_node(id).unwrap().as_deref(), area, "{id}");
    }

    let unresolved = store.node_display(&g.unresolved).unwrap().unwrap();
    assert_eq!(unresolved.kind, StoredNodeKind::Unresolved);
    assert_eq!(unresolved.display, format!("{SERVER}::missingSdk"));
    assert_eq!(unresolved.path.as_deref(), Some(SERVER));

    let depth_one = store.list_areas(Some(1)).unwrap();
    assert_eq!(
        depth_one
            .iter()
            .map(|a| a.path_prefix.as_str())
            .collect::<Vec<_>>(),
        ["src", "tests"]
    );
    let all = store.list_areas(None).unwrap();
    assert_eq!(
        all.iter()
            .map(|a| a.path_prefix.as_str())
            .collect::<Vec<_>>(),
        ["src", "tests", "src/api"]
    );

    let limited = store.function_ids_for_path(SERVER, 0).unwrap();
    assert!(limited.ids.is_empty());
    let one = store.node_ids_for_path(SERVER, 1).unwrap();
    assert_eq!((one.ids.len(), one.truncated), (1, true));
}

#[test]
fn node_ids_carry_their_kind_and_every_surface_kind_is_recognised() {
    let temp = tempfile::tempdir().unwrap();
    let store = GraphStore::open(temp.path()).unwrap();
    let mut session = store.begin_index().unwrap();
    for (kind, _) in KINDS {
        insert_surface(&mut session, &surface(kind, SERVER, "probe")).unwrap();
    }
    session.commit().unwrap();
    for (kind, stored) in KINDS {
        let id = format!("{}:Repo:{SERVER}:probe", kind.label());
        let display = store.node_display(&id).unwrap().unwrap();
        assert_eq!(display.kind, stored, "{id}");
        assert_eq!(display.name, "probe");
        let node = store.get_node(&id).unwrap().unwrap();
        assert_eq!(node.kind(), stored, "{id}");
        assert_eq!(node.id(), id);
    }
    assert_eq!(store.node_display("nonsense:Repo").unwrap(), None);
}

#[test]
fn entity_overview_and_risk_queries_order_and_bound_their_rows() {
    let g = graph();
    let store = GraphStore::open_read_only(g.root()).unwrap();

    let overview = store.overview(1, 1, 2).unwrap();
    assert_eq!(overview.areas.len(), 1);
    assert_eq!(overview.areas[0].path_prefix, "src");
    assert_eq!(overview.entrypoint_paths, [SERVER]);
    assert_eq!(
        overview
            .risks
            .iter()
            .map(|r| r.reason.as_str())
            .collect::<Vec<_>>(),
        ["auth code", "token handling"]
    );
    assert_eq!(
        overview.repo.unwrap().commit_hash.as_deref(),
        Some("abc123")
    );

    let empty = OverviewV2Limits {
        directory_limit: 0,
        unresolved_limit: 0,
        ..OverviewV2Limits::default()
    };
    let none = store.overview_v2(empty).unwrap();
    assert!(none.directories.is_empty() && none.unresolved.is_empty());
    let full = store.overview_v2(OverviewV2Limits::default()).unwrap();
    assert_eq!(full.repository.unwrap().name, "Repo");
    assert_eq!(
        full.directories
            .iter()
            .map(|d| d.path.as_str())
            .collect::<Vec<_>>(),
        ["src", "src/api", "tests"]
    );
    assert_eq!(full.unresolved.len(), 1);
    assert_eq!(full.surfaces.len(), 6);

    let reasons = |query: &str| {
        store
            .risk_for_node_or_path(query)
            .unwrap()
            .into_iter()
            .map(|risk| risk.reason)
            .collect::<Vec<_>>()
    };
    // A node answers for its own file and every directory above it.
    assert_eq!(reasons(&g.check), ["auth code", "token handling", "broad"]);
    // A directory answers for everything recorded below it.
    assert_eq!(
        reasons("src/api/"),
        ["auth code", "token handling", "broad"]
    );
    assert_eq!(reasons("docs/none.md"), Vec::<String>::new());
    assert_eq!(reasons("/"), Vec::<String>::new());
}

#[test]
fn symbol_queries_filter_by_kind_path_area_and_limit() {
    let g = graph();
    let store = GraphStore::open_read_only(g.root()).unwrap();

    let exact = store.find_symbols("handleLogin", None).unwrap();
    assert_eq!(exact.len(), 1);
    assert_eq!(
        (exact[0].id.as_str(), exact[0].line),
        (g.login.as_str(), 12)
    );
    assert!(
        store
            .find_symbols("handleLogin", Some(StoredNodeKind::Class))
            .unwrap()
            .is_empty()
    );

    assert!(store.symbols_matching("   ").unwrap().is_empty());
    let ids = |options: SymbolMatchOptions| {
        store
            .symbols_matching_with("login", options)
            .unwrap()
            .into_iter()
            .map(|candidate| candidate.symbol.id)
            .collect::<Vec<_>>()
    };
    assert!(
        ids(SymbolMatchOptions {
            limit: 0,
            ..Default::default()
        })
        .is_empty()
    );
    assert_eq!(
        ids(SymbolMatchOptions {
            limit: 2,
            ..Default::default()
        })
        .len(),
        2
    );
    let proxies = ids(SymbolMatchOptions {
        kind: Some(StoredNodeKind::ProxySurface),
        ..Default::default()
    });
    assert_eq!(proxies, std::slice::from_ref(&g.proxy));
    let under = ids(SymbolMatchOptions {
        path_prefix: Some("src/worker".into()),
        ..Default::default()
    });
    assert!(under.contains(&g.proxy) && under.contains(&g.worker));
    assert!(!under.contains(&g.login));
    let in_area = ids(SymbolMatchOptions {
        area_id: Some("area:Repo:tests".into()),
        ..Default::default()
    });
    assert_eq!(in_area, std::slice::from_ref(&g.behavior));

    let by_area = store.symbols_matching("tests").unwrap();
    let hit = by_area.iter().find(|c| c.symbol.id == g.behavior).unwrap();
    assert!(hit.signals.area && hit.signals.path);
}

#[test]
fn anchor_and_boundary_candidates_respect_their_budgets() {
    let g = graph();
    let store = GraphStore::open_read_only(g.root()).unwrap();

    assert!(
        store
            .task_anchor_candidates(&["login"], 0)
            .unwrap()
            .is_empty()
    );
    // One-character tokens carry no signal.
    assert!(
        store
            .task_anchor_candidates(&["l", " "], 10)
            .unwrap()
            .is_empty()
    );
    let found = store
        .task_anchor_candidates(&["src", "checkToken"], 50)
        .unwrap();
    let area = found.iter().find(|c| c.node.id == "area:Repo:src").unwrap();
    assert_eq!(area.node.kind, StoredNodeKind::Area);
    assert!(area.signals.area);
    assert_eq!(found[0].matched_tokens.len(), 2, "both tokens rank first");

    assert!(
        store
            .usage_boundary_candidates("src", None, 0)
            .unwrap()
            .is_empty()
    );
    let all = store
        .usage_boundary_candidates("src/api", None, 50)
        .unwrap();
    let paths = all
        .iter()
        .map(|c| c.node.path.clone().unwrap())
        .collect::<Vec<_>>();
    let mut sorted = paths.clone();
    sorted.sort();
    assert_eq!(paths, sorted);
    assert!(
        all.iter()
            .any(|c| c.node.id == g.route && c.symbol.is_none())
    );
    assert!(
        all.iter()
            .all(|c| c.node.kind != StoredNodeKind::Unresolved)
    );
    let classes = store
        .usage_boundary_candidates("src", Some(StoredNodeKind::Class), 50)
        .unwrap();
    assert_eq!(classes.len(), 1);
    assert_eq!(classes[0].symbol.as_ref().unwrap().name, "SessionStore");
    assert_eq!(
        store
            .usage_boundary_candidates("src", None, 1)
            .unwrap()
            .len(),
        1
    );
}
