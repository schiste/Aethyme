//! Modification times of the store and its fragments.

use super::*;

pub(in crate::explore) const SURFACE_FLOW_IGNORED_DIRS: &[&str] = &[
    ".aethyme",
    ".git",
    ".hg",
    ".svn",
    ".tox",
    ".venv",
    "__pycache__",
    "build",
    "coverage",
    "dist",
    "node_modules",
    "target",
    "vendor",
];

pub(in crate::explore) const BACKEND_PATTERNS: &[&str] = &[
    "backend/",
    "backend.",
    "server/",
    "server.",
    "api/",
    "api.",
    "services/",
    "services.",
];

pub(in crate::explore) const EDGE_PROXY_PATTERNS: &[&str] = &[
    "cloudflare",
    "edge/",
    "functions/_middleware",
    "middleware.ts",
    "middleware.js",
    "netlify/functions",
    "proxy/",
    "proxy.",
    "vercel.json",
    "worker.",
    "workers/",
];

pub(in crate::explore) const ROUTE_PATTERNS: &[&str] = &[
    "api_views.",
    "app.py",
    "controller",
    "routes/",
    "routes.",
    "router",
    "urls.py",
    "views.py",
];

pub(in crate::explore) const MIDDLEWARE_PATTERNS: &[&str] =
    &["middleware", "interceptor", "filter"];

pub(in crate::explore) const WEBHOOK_PATTERNS: &[&str] = &["webhook", "hooks/"];

pub(in crate::explore) const CLI_PATTERNS: &[&str] =
    &["/bin/", "cli.", "cmd/", "command", "manage.py", "scripts/"];

pub(in crate::explore) const JOB_QUEUE_PATTERNS: &[&str] = &[
    "celery",
    "cron",
    "job",
    "queue",
    "scheduler",
    "tasks.py",
    "worker.",
];

pub(in crate::explore) const CREDENTIAL_PATTERNS: &[&str] = &[
    "api_key",
    "auth",
    "credential",
    "jwt",
    "oauth",
    "oidc",
    "permission",
    "rbac",
    "token",
];

pub(in crate::explore) const LIVE_TEST_PATTERNS: &[&str] = &[
    ".spec.",
    ".test.",
    "/test/",
    "/tests/",
    "e2e/",
    "fixture",
    "integration",
];

pub(in crate::explore) const BACKEND_SEMANTIC_TERMS: &[&str] = &[];

pub(in crate::explore) const EDGE_PROXY_SEMANTIC_TERMS: &[&str] =
    &["worker_surface", "proxy_surface", "forwards_to"];

pub(in crate::explore) const ROUTE_SEMANTIC_TERMS: &[&str] = &["route_surface"];

pub(in crate::explore) const MIDDLEWARE_SEMANTIC_TERMS: &[&str] =
    &["middleware_installation", "installs_middleware"];

pub(in crate::explore) const WEBHOOK_SEMANTIC_TERMS: &[&str] = &["webhook_surface"];

pub(in crate::explore) const CLI_SEMANTIC_TERMS: &[&str] = &["cli_surface"];

pub(in crate::explore) const JOB_QUEUE_SEMANTIC_TERMS: &[&str] = &["job_surface", "queue_surface"];

pub(in crate::explore) const CREDENTIAL_SEMANTIC_TERMS: &[&str] = &[
    "credential_operation",
    "validates_credential",
    "authorizes",
    "issues_credential",
    "rewrites_header",
    "stores_credential",
    "uses_credential",
];

pub(in crate::explore) const LIVE_TEST_SEMANTIC_TERMS: &[&str] =
    &["behavior_test_surface", "tested_by"];

pub(in crate::explore) const SURFACE_FLOW_SEMANTIC_TERMS: &[&str] = &[
    "route_surface",
    "worker_surface",
    "proxy_surface",
    "webhook_surface",
    "cli_surface",
    "job_surface",
    "queue_surface",
    "middleware_installation",
    "credential_operation",
    "behavior_test_surface",
    "forwards_to",
    "installs_middleware",
    "validates_credential",
    "authorizes",
    "issues_credential",
    "rewrites_header",
    "stores_credential",
    "tested_by",
    "uses_credential",
];

pub(in crate::explore) const SURFACE_COVERAGE_SPECS: &[SurfaceCoverageSpec] = &[
    SurfaceCoverageSpec {
        key: "backend",
        label: "backend service/application code",
        patterns: BACKEND_PATTERNS,
        semantic_terms: BACKEND_SEMANTIC_TERMS,
    },
    SurfaceCoverageSpec {
        key: "edge_proxy",
        label: "edge worker/proxy/gateway ingress",
        patterns: EDGE_PROXY_PATTERNS,
        semantic_terms: EDGE_PROXY_SEMANTIC_TERMS,
    },
    SurfaceCoverageSpec {
        key: "route",
        label: "HTTP route/controller/view surface",
        patterns: ROUTE_PATTERNS,
        semantic_terms: ROUTE_SEMANTIC_TERMS,
    },
    SurfaceCoverageSpec {
        key: "middleware",
        label: "middleware/filter/interceptor installation",
        patterns: MIDDLEWARE_PATTERNS,
        semantic_terms: MIDDLEWARE_SEMANTIC_TERMS,
    },
    SurfaceCoverageSpec {
        key: "webhook",
        label: "webhook ingress surface",
        patterns: WEBHOOK_PATTERNS,
        semantic_terms: WEBHOOK_SEMANTIC_TERMS,
    },
    SurfaceCoverageSpec {
        key: "cli",
        label: "CLI/command entrypoint surface",
        patterns: CLI_PATTERNS,
        semantic_terms: CLI_SEMANTIC_TERMS,
    },
    SurfaceCoverageSpec {
        key: "job_queue",
        label: "job/queue/cron/worker surface",
        patterns: JOB_QUEUE_PATTERNS,
        semantic_terms: JOB_QUEUE_SEMANTIC_TERMS,
    },
    SurfaceCoverageSpec {
        key: "credential",
        label: "credential issue/store/use/validation surface",
        patterns: CREDENTIAL_PATTERNS,
        semantic_terms: CREDENTIAL_SEMANTIC_TERMS,
    },
    SurfaceCoverageSpec {
        key: "live_behavior_test",
        label: "integration/e2e/spec test surface",
        patterns: LIVE_TEST_PATTERNS,
        semantic_terms: LIVE_TEST_SEMANTIC_TERMS,
    },
];
