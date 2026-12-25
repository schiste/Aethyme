import re


def tree(files, module):
    """The module's file and every file split out of it."""
    return [(p, data) for p, data in sorted(files.items())
            if p == module + ".rs" or p.startswith(module + "/")]


def audit(files):
    owners = {
        b"base32_lower": "collaboration_identity_store",
        b"parse_oid": "main_graph",
        b"tail_lines": "bounded_output",
        b"confirmed_absent_until": "gates",
    }
    for module in ("collaboration_identity_store","collaboration_cli","main_graph","push_related",
                   "verify_loop","broker/status_helpers","bounded_output","gate_cache_gc","gates"):
        for path, data in tree(files, f"aethyme-broker/src/{module}"):
            for name in re.findall(rb"\bfn (\w+)\(", data):
                if name in owners and module != owners[name]:
                    yield f"{path}: reuse {owners[name]}::{name.decode()}"


def self_test():
    path = "aethyme-broker/src/verify_loop.rs"
    if not list(audit({path: b"fn tail_lines(t: &str) {}"})):
        raise SystemExit("Duplicated tail rendering accepted")
    if list(audit({path: b"use crate::bounded_output::tail_lines;"})):
        raise SystemExit("Shared tail rendering rejected")
    child = "aethyme-broker/src/collaboration_cli/run/options.rs"
    if not list(audit({child: b"fn base32_lower(b: &[u8]) {}"})):
        raise SystemExit("Duplicated encoder in a child module accepted")
    owner = "aethyme-broker/src/collaboration_identity_store/replay_reads.rs"
    if list(audit({owner: b"fn base32_lower(b: &[u8]) {}"})):
        raise SystemExit("Encoder in its owner's child module rejected")
    split = "aethyme-broker/src/broker/status_helpers/repair_run.rs"
    if not list(audit({split: b"fn tail_lines(t: &str) {}"})):
        raise SystemExit("Duplicated tail rendering in a status helper child accepted")
