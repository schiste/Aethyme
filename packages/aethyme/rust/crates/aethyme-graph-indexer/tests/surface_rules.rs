//! Each surface rule turns the line it recognizes into a named surface node.

use std::collections::BTreeSet;
use std::path::Path;

use aethyme_graph_indexer::{IndexerContext, WalkOptions, index_repo_to_disk};
use aethyme_graph_schema::NodeKind::{
    self, BehaviorTestSurface, CredentialOperation, MiddlewareInstallation, ProxySurface,
    RouteSurface, WorkerSurface,
};
use aethyme_graph_storage::read_fragment;

/// Index one repository holding `files` and return each file's named nodes.
fn index(
    files: &[(&str, &str)],
) -> (
    tempfile::TempDir,
    impl Fn(&str) -> BTreeSet<(NodeKind, String)>,
) {
    let temp = tempfile::tempdir().unwrap();
    for (relative, contents) in files {
        let path = temp.path().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }
    let context = IndexerContext::new("surfaces", temp.path(), "0.1.0").unwrap();
    index_repo_to_disk(&context, &WalkOptions::default()).unwrap();
    let root = temp.path().to_path_buf();
    let surfaces = move |file: &str| named(&root, file);
    (temp, surfaces)
}

fn named(root: &Path, file: &str) -> BTreeSet<(NodeKind, String)> {
    read_fragment(root, file)
        .unwrap()
        .nodes()
        .iter()
        .filter(|node| {
            matches!(
                node.kind(),
                BehaviorTestSurface
                    | CredentialOperation
                    | MiddlewareInstallation
                    | ProxySurface
                    | RouteSurface
                    | WorkerSurface
            )
        })
        .map(|node| (node.kind(), node.name().unwrap_or_default().to_owned()))
        .collect()
}

fn assert_has(found: &BTreeSet<(NodeKind, String)>, expected: &[(NodeKind, &str)]) {
    for (kind, name) in expected {
        assert!(
            found.contains(&(*kind, (*name).to_owned())),
            "{kind:?} `{name}` missing from {found:?}"
        );
    }
}

#[test]
fn django_routes_middleware_and_rest_defaults() {
    let (_temp, surfaces) = index(&[
        (
            "app/urls.py",
            "urlpatterns = [\n    path('admin/', admin),\n    re_path(r'^x\\'y$', view),\n]\n",
        ),
        (
            "app/settings.py",
            "MIDDLEWARE = [\n    'app.middleware.First',\n    'not.it',\n]\n\
             REST_FRAMEWORK = {\n    'DEFAULT_AUTHENTICATION_CLASSES': [\n        \
             'rest.TokenAuthentication',\n    ],\n    'DEFAULT_PERMISSION_CLASSES': [\n        \
             'rest.IsAuthenticated',\n    ],\n}\n",
        ),
        (
            "app/views.py",
            "@login_required\ndef a(request):\n    token = issue_token('session')\n    \
             verify(token)\n    store(token)\n@permission_required('x')\ndef b(): pass\n",
        ),
    ]);
    assert_has(
        &surfaces("app/urls.py"),
        &[
            (RouteSurface, "route:admin/"),
            (RouteSurface, "route:^x\\'y$"),
        ],
    );
    let settings = surfaces("app/settings.py");
    assert_has(
        &settings,
        &[
            (MiddlewareInstallation, "app.middleware.First"),
            (MiddlewareInstallation, "rest.TokenAuthentication"),
            (MiddlewareInstallation, "rest.IsAuthenticated"),
        ],
    );
    assert!(!settings.contains(&(MiddlewareInstallation, "not.it".to_owned())));
    assert_has(
        &surfaces("app/views.py"),
        &[
            (CredentialOperation, "decorator:login_required"),
            (CredentialOperation, "decorator:permission_required"),
            (CredentialOperation, "issue:session"),
            (CredentialOperation, "validate:verify(token)"),
            (CredentialOperation, "store:store(token)"),
        ],
    );
}

#[test]
fn javascript_workers_routes_middleware_proxies_and_headers() {
    let (_temp, surfaces) = index(&[
        (
            "src/server.ts",
            "export default {\n  async fetch(request) {\n    return fetch(\"https://up.example/a\");\n  },\n};\n\
             app.get(\"/users\", list);\napp.post(\"relative\", list);\napp.use(logger);\n\
             app.use(\"/static\", files);\nheaders.set(\"Authorization\", value);\n\
             headers.append(\"cookie\", value);\nheaders.set(\"x-trace\", value);\n",
        ),
        (
            "functions/_middleware.js",
            "export function onRequest(context) {\n  return fetch(upstream);\n}\n",
        ),
    ]);
    assert_has(
        &surfaces("src/server.ts"),
        &[
            (WorkerSurface, "fetch"),
            (ProxySurface, "proxy:https://up.example/a"),
            (RouteSurface, "GET /users"),
            (MiddlewareInstallation, "logger"),
            (MiddlewareInstallation, "/static"),
            (CredentialOperation, "header:authorization"),
            (CredentialOperation, "header:cookie"),
            (MiddlewareInstallation, "header:mutation"),
        ],
    );
    assert_has(
        &surfaces("functions/_middleware.js"),
        &[
            (WorkerSurface, "functions/_middleware"),
            (ProxySurface, "proxy:fetch_proxy"),
        ],
    );
}

#[test]
fn deployment_configuration_names_proxies_and_auth_settings() {
    let (_temp, surfaces) = index(&[
        (
            "deploy/app.env.yaml",
            "destination: \"https://backend.example\"\nupstream: backend\n\
             AUTH_TOKEN: value\n# SECRET: commented\nplain: value\n",
        ),
        (
            "netlify.toml",
            "from = \"/api/*\"\nto = \"/functions/api\"\n",
        ),
    ]);
    let yaml = surfaces("deploy/app.env.yaml");
    assert_has(
        &yaml,
        &[
            (ProxySurface, "https://backend.example"),
            (ProxySurface, "backend"),
            (CredentialOperation, "env:AUTH_TOKEN"),
        ],
    );
    assert!(
        !yaml.iter().any(|(_, name)| name.contains("SECRET")),
        "{yaml:?}"
    );
    assert_has(
        &surfaces("netlify.toml"),
        &[(ProxySurface, "/api/*"), (ProxySurface, "/functions/api")],
    );
}

#[test]
fn tests_that_exercise_auth_are_behavior_surfaces() {
    let (_temp, surfaces) = index(&[
        (
            "tests/test_login.py",
            "def test_login_rejects():\n    pass\nasync def test_route_allows():\n    pass\n",
        ),
        (
            "src/auth.test.ts",
            "describe(\"token expiry\", () => {});\n",
        ),
        ("tests/helpers.py", "AUTH = 1\n"),
        ("tests/test_math.py", "def test_add():\n    pass\n"),
    ]);
    assert_has(
        &surfaces("tests/test_login.py"),
        &[
            (BehaviorTestSurface, "test_login_rejects"),
            (BehaviorTestSurface, "test_route_allows"),
        ],
    );
    assert_has(
        &surfaces("src/auth.test.ts"),
        &[(BehaviorTestSurface, "token expiry")],
    );
    assert_has(
        &surfaces("tests/helpers.py"),
        &[(BehaviorTestSurface, "auth behavior coverage")],
    );
    assert_eq!(surfaces("tests/test_math.py"), BTreeSet::new());
}
