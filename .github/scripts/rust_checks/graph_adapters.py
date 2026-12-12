import re


def audit(files):
    for path, data in files.items():
        if not path.startswith("aethyme-engine/src/"):
            continue
        if path != "aethyme-engine/src/model/edge.rs" and b"fn edge_kind_label(" in data:
            yield f"{path}: reuse model::edge::edge_kind_label"
        if b"fn is_operational_config_path(" in data:
            yield f"{path}: reuse the producer's config path predicate"


def self_test():
    path = "aethyme-engine/src/map.rs"
    for name in (b"edge_kind_label", b"is_operational_config_path"):
        if not list(audit({path: b"fn " + name + b"() {}"})):
            raise SystemExit("Local graph policy copy accepted")
    if list(audit({path: b"use aethyme_producers::configs::is_operational_config_path;"})):
        raise SystemExit("Shared config rule rejected")
