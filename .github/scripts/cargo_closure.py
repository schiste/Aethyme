"""Audit locked production edges on every target, including build scripts."""

import json
import subprocess
from collections import defaultdict, deque

TEST_ONLY = {"aethyme-testkit", "criterion"}


def inspect_graph(metadata):
    """Follow Cargo IDs so renames and alternative versions stay distinct."""
    if not metadata.get("resolve") or not metadata.get("workspace_members"):
        raise ValueError("Cargo metadata must include a resolved workspace")
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    packages = {package["id"]: package for package in metadata["packages"]}
    pending = deque(
        (key, ()) for key in sorted(metadata["workspace_members"])
        if packages[key]["name"] != "aethyme-testkit"
    )
    if not pending:
        raise ValueError("Cargo metadata contains no production roots")
    seen, versions, violations = set(), defaultdict(set), []
    while pending:
        key, path = pending.popleft()
        if key in seen:
            continue
        seen.add(key)
        package = packages[key]
        name, version = package["name"], package["version"]
        versions[name].add(version)
        path = (*path, f"{name}@{version}")
        if name in TEST_ONLY:
            violations.append(" -> ".join(path))
        for dep in nodes[key]["deps"]:
            if not dep["dep_kinds"]:
                raise ValueError(f"Unresolved edge from {key} to {dep['pkg']}")
            if any(edge["kind"] != "dev" for edge in dep["dep_kinds"]):
                pending.append((dep["pkg"], path))

    duplicates = {k: sorted(v) for k, v in versions.items() if len(v) > 1}
    return len(seen), duplicates, sorted(violations)


def main():
    raw = subprocess.check_output([
        "cargo", "metadata", "--locked", "--format-version", "1",
        "--all-features", "--manifest-path", "packages/aethyme/rust/Cargo.toml",
    ])
    count, duplicates, paths = inspect_graph(json.loads(raw))
    print(f"Production dependency closure across all targets and features: {count} packages")
    print("Multiple resolved versions:", json.dumps(duplicates, sort_keys=True))
    for path in paths:
        print(f"Test-only package reachable in production: {path}")
    return int(bool(paths))


if __name__ == "__main__":
    raise SystemExit(main())
