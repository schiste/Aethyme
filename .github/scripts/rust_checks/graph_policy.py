import re


def audit(files):
    for path, data in files.items():
        if not path.startswith("aethyme-engine/src/"):
            continue
        if re.search(rb"\bfn (?:config_(?:weight|family_key|is_overview_eligible)_redb|repo_navigation_seed)\(", data):
            yield f"{path}: share the overview policy between adapters"
        if ("/graph/overview/" in path or path.endswith("/graph/overview.rs")) and b"seed.contains(" in data:
            yield f"{path}: index previously emitted seed paths"


def self_test():
    path = "aethyme-engine/src/graph/navigation.rs"
    if not list(audit({path: b"fn config_weight_redb(name: &str) {}"})):
        raise SystemExit("Duplicated graph ranking accepted")
    if list(audit({path: b"fn repo_navigation_seed_redb() {}"})):
        raise SystemExit("Storage adapter incorrectly rejected")
