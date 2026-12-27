"""Constrain report reads before materializing event payloads."""
import re

ROOT = "aethyme-broker/src/"
COMMAND = ROOT + "cli/insights/assembly"
STORE = ROOT + "store/queue/insight_events.rs"
RULES = {
    COMMAND: re.compile(rb"events_after_filtered\s*\([^;]*?Some\((?:prefix|crate::events::GATE_CACHE\w*)\)"),
    STORE: re.compile(rb"SELECT\s+\*\s+FROM", re.I),
}


def tree(files, module):
    """The module's file and every file split out of it."""
    return [(p, data) for p, data in sorted(files.items())
            if p == module + ".rs" or p.startswith(module + "/")]


def audit(files):
    for module, pattern in RULES.items():
        for path, data in tree(files, module.removesuffix(".rs")):
            for match in pattern.finditer(data):
                line = data.count(b"\n", 0, match.start()) + 1
                yield f"{path}:{line}: project report data and apply the window in SQL"


def self_test():
    command = b"store.events_after_filtered(0, i64::MAX, Some(prefix))"
    sample = {COMMAND + ".rs": command, COMMAND + "/child.rs": command,
              STORE: b"select * from events"}
    if len(list(audit(sample))) != 3 or list(audit({STORE: b"SELECT COUNT(*) FROM events"})):
        raise SystemExit("insights projection self-test failed")
