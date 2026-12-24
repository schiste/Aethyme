import re


def tree(files, module):
    """The module's file and every file split out of it."""
    return [(p, data) for p, data in sorted(files.items())
            if p == module + ".rs" or p.startswith(module + "/")]


def audit(files):
    for path, data in tree(files, "aethyme-broker/src/transcripts/linkage"):
        body = data.partition(b"fn linkage(")[2].split(b"\n    }", 1)[0]
        if b".query_row(" in body or re.search(rb"FROM\s+sessions\s+WHERE\s+id\s*=", body, re.I):
            yield f"{path}: batch linked session reads per database"


def self_test():
    path = "aethyme-broker/src/transcripts/linkage.rs"
    if not list(audit({path: b"fn linkage() { for link in links { conn.query_row(sql); } }"})):
        raise SystemExit("Per-session query accepted")
    if list(audit({path: b"fn linkage() { SELECT id FROM sessions WHERE id IN (...) }"})):
        raise SystemExit("Batch rejected")
    child = "aethyme-broker/src/transcripts/linkage/sessions.rs"
    if not list(audit({child: b"fn linkage() { conn.query_row(sql); }"})):
        raise SystemExit("Per-session query in a child module was accepted")
