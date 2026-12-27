"""Workspace checks for projections, boolean configuration and production imports."""

import graphlib
import re
import tomllib

# Full-row consumers need a stable snapshot of every column.
FULL_ROWS = {
    "aethyme-broker/src/collaboration_sensitive/database_inventory.rs": (
        "SELECT * FROM {}",
    ),
    "aethyme-broker/src/local_authority.rs": ('SELECT * FROM \\"{quoted}\\"',),
    "aethyme-broker/src/local_compatibility.rs": ('SELECT * FROM \\"{}\\"',),
    "aethyme-broker/src/store/pull_requests.rs": (
        "SELECT * FROM {table} WHERE id IN ({placeholders}) ORDER BY id",
        "SELECT q.* FROM merge_queue q",
    ),
}
TEST_PATH = re.compile(
    r"/(?:[^/]*_)?(?:tests?|test_support|testdata|testsupport)(?:/|\.rs$)"
)
STAR = re.compile(rb"\bSELECT\s+(?:\w+\.)?\*\s+FROM\b", re.I)
SWITCH = re.compile(
    rb'\benv::var(?:_os)?\s*\(\s*"[A-Z0-9_]*(?:ENABLE_[A-Z0-9_]+|_ENABLED)"\s*\)\s*\.(?:is_ok|is_some)\('
)


def layers(files):
    manifests = {
        p: tomllib.loads(b.decode())
        for p, b in files.items()
        if p.endswith("/Cargo.toml")
    }
    names = {m["package"]["name"] for m in manifests.values()}
    graph = {}
    for path, manifest in manifests.items():
        name = manifest["package"]["name"]
        deps = graph.setdefault(name, set())
        # Cargo permits dev cycles. A build script is a production edge.
        for table in [manifest, *manifest.get("target", {}).values()]:
            for section in ("dependencies", "build-dependencies"):
                for key, spec in table.get(section, {}).items():
                    dep = spec.get("package", key) if isinstance(spec, dict) else key
                    if dep == "criterion":
                        yield f"{path}: criterion belongs in dev-dependencies"
                    if dep in names:
                        deps.add(dep)
        if (
            name in {"aethyme-config", "aethyme-contracts", "aethyme-graph-schema"}
            and deps
        ):
            yield f"{path}: foundation depends on {sorted(deps)}"
        if name not in {"aethyme-cli", "aethyme-broker"} and deps & {
            "aethyme-cli",
            "aethyme-broker",
        }:
            yield f"{path}: library depends on CLI or broker"
        if "aethyme-testkit" in deps:
            yield f"{path}: testkit belongs in dev-dependencies"
    try:
        tuple(graphlib.TopologicalSorter(graph).static_order())
    except graphlib.CycleError as cycle:
        yield "Cargo.toml: production cycle " + " -> ".join(cycle.args[1])


def full_rows(path):
    """Allowances for a module's file and every file split out of it."""
    for module, queries in FULL_ROWS.items():
        if path == module or path.startswith(module.removesuffix(".rs") + "/"):
            yield from queries


def audit(files):
    yield from layers(files)
    for path, data in files.items():
        if "/src/" not in path or not path.endswith(".rs") or TEST_PATH.search(path):
            continue
        # Avoid scanning every test fixture string in large modules.
        if b"ENABLE_" in data or b"_ENABLED" in data:
            for match in SWITCH.finditer(data):
                line = data.count(b"\n", 0, match.start()) + 1
                yield f"{path}:{line}: parse switch values explicitly"
        if b"*" not in data or b"select" not in data.lower():
            continue
        # Migration SQL copies entire tables by design.
        if path.startswith("aethyme-broker/src/schema/") or path in {
            "aethyme-broker/src/schema.rs",
            "aethyme-broker/src/collaboration_state/schema_migrations.rs",
        }:
            continue
        source = data.split(b"#[cfg(test)]\nmod tests", 1)[0]
        for match in STAR.finditer(source):
            if any(
                source.startswith(sql.encode(), match.start())
                for sql in full_rows(path)
            ):
                continue
            line = source.count(b"\n", 0, match.start()) + 1
            yield f"{path}:{line}: project the columns this reader consumes"


def self_test():
    path = "service/src/queries.rs"
    for bad in [
        b"select\n account.* from accounts",
        b'std::env::var("LOG_ENABLED").is_ok()',
        b'env::var_os("ENABLE_RUN").is_some()',
    ]:
        if not list(audit({path: bad})):
            raise SystemExit(f"Unexpected workspace check pass for {bad!r}")
    child = "aethyme-broker/src/schema/migrations_v01_v16.rs"
    if list(audit({child: b"INSERT INTO events_new SELECT * FROM events"})):
        raise SystemExit("Migration copy in a child module rejected")
    child = "aethyme-broker/src/store/pull_requests/gc_deletion.rs"
    if list(audit({child: b"SELECT q.* FROM merge_queue q"})):
        raise SystemExit("Allowed projection in a child module rejected")
    if not list(audit({child: b"SELECT * FROM sessions"})):
        raise SystemExit("Unprojected read in a child module accepted")
    child = "aethyme-broker/src/local_authority/inspection.rs"
    if list(audit({child: b'SELECT * FROM \\"{quoted}\\"'})):
        raise SystemExit("Full-row allowance lost in a child module")
    if not list(audit({child: b"SELECT * FROM accounts"})):
        raise SystemExit("Unprojected read in a child module was accepted")
    if list(audit({path: b'SELECT count(*) FROM t; env::var_os("HOME").is_some()'})):
        raise SystemExit("Count or path presence rejected")
    pair = {
        "a/Cargo.toml": b'[package]\nname="a"\n[dependencies]\nb="1"',
        "b/Cargo.toml": b'[package]\nname="b"\n[dev-dependencies]\na="1"',
    }
    pair["b/Cargo.toml"] += b'\ncriterion = "0.5"'
    if list(audit(pair)):
        raise SystemExit("Dev-only edge rejected")
    for section in ("dependencies", "build-dependencies", "target.'cfg(unix)'.dependencies"):
        manifest = f'[package]\nname="app"\n[{section}]\nbench={{package="criterion",version="0.5"}}'
        if list(layers({"app/Cargo.toml": manifest.encode()})) != [
            "app/Cargo.toml: criterion belongs in dev-dependencies"
        ]:
            raise SystemExit(f"Benchmark dependency accepted in {section}")
    pair["b/Cargo.toml"] = b"""[package]
name="b"
[target.'cfg(unix)'.dependencies]
alias={package="a",version="1"}"""
    if not any("cycle" in e for e in audit(pair)):
        raise SystemExit("Aliased production cycle accepted")
    pair["a/Cargo.toml"] = b'[package]\nname="aethyme-config"\n[dependencies]\nb="1"'
    if not any("foundation" in e for e in audit(pair)):
        raise SystemExit("Foundation import accepted")
    for child in (
        "aethyme-broker/src/collaboration_sensitive/purge.rs",
        "aethyme-broker/src/collaboration_state/initialise.rs",
    ):
        if not list(audit({child: b"SELECT * FROM incidents"})):
            raise SystemExit(f"Unprojected read accepted in {child}")
