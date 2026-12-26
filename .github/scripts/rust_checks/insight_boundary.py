"""Keep SQLite out of the report command and computation."""
import re

ROOT = "aethyme-broker/src/"
REPORT = re.compile(r"^(?:cli/)?insights(?:/.*)?\.rs$")
SQLITE = re.compile(rb"\brusqlite\s*::|\.\s*(?:connection(?:_mut)?|query_row|unchecked_transaction)\s*\(")


def audit(files):
    for path, data in files.items():
        if not path.startswith(ROOT) or not REPORT.fullmatch(path[len(ROOT):]):
            continue
        if "tests" in path.split("/") or path.endswith(("/tests.rs", "_tests.rs")):
            continue
        for line, source in enumerate(data.splitlines(), 1):
            if SQLITE.search(source.split(b"//", 1)[0]):
                yield f"{path}:{line}: move SQLite access behind BrokerStore"


def self_test():
    sample = {
        ROOT + "cli/insights/assembly.rs": b"store.connection().query_row(sql, [], f)",
        ROOT + "insights.rs": b"use rusqlite::Connection;",
        ROOT + "store/queue/insights.rs": b"conn.query_row(sql, [], f)",
        ROOT + "cli/insights/tests.rs": b"store.connection()",
        ROOT + "cli/insights.rs": b"store.insight_snapshot()? // .connection()",
    }
    if [s.split(":")[0] for s in audit(sample)] != list(sample)[:2]:
        raise SystemExit("insights store boundary self-test failed")
