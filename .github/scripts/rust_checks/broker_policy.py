import re


def audit(files):
    owners = {
        b"base32_lower": "collaboration_identity_store",
        b"parse_oid": "main_graph",
        b"tail_lines": "bounded_output",
        b"confirmed_absent_until": "gates",
    }
    for module in ("collaboration_identity_store","collaboration_cli","main_graph","push_related",
                   "verify_loop","broker/status_helpers","bounded_output","gate_cache_gc","gates"):
        path = f"aethyme-broker/src/{module}.rs"
        for name in re.findall(rb"\bfn (\w+)\(", files.get(path,b"")):
            if name in owners and module != owners[name]:
                yield f"{path}: reuse {owners[name]}::{name.decode()}"


def self_test():
    path = "aethyme-broker/src/verify_loop.rs"
    if not list(audit({path: b"fn tail_lines(t: &str) {}"})):
        raise SystemExit("Duplicated tail rendering accepted")
    if list(audit({path: b"use crate::bounded_output::tail_lines;"})):
        raise SystemExit("Shared tail rendering rejected")
