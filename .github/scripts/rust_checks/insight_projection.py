"""Constrain report reads before materializing event payloads."""
import re

ROOT = "aethyme-broker/src/"
COMMAND = ROOT + "cli/insights/assembly.rs"
STORE = ROOT + "store/queue/insight_events.rs"
RULES = {
    COMMAND: re.compile(rb"events_after_filtered\s*\([^;]*?Some\((?:prefix|crate::events::GATE_CACHE\w*)\)"),
    STORE: re.compile(rb"SELECT\s+\*\s+FROM", re.I),
}


def audit(files):
    for path, pattern in RULES.items():
        data = files.get(path, b"")
        for match in pattern.finditer(data):
            line = data.count(b"\n", 0, match.start()) + 1
            yield f"{path}:{line}: project report data and apply the window in SQL"


def self_test():
    sample = {COMMAND: b"store.events_after_filtered(0, i64::MAX, Some(prefix))",
              STORE: b"select * from events"}
    if len(list(audit(sample))) != 2 or list(audit({STORE: b"SELECT COUNT(*) FROM events"})):
        raise SystemExit("insights projection self-test failed")
