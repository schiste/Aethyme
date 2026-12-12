import re


def audit(files):
    path = "aethyme-broker/src/transcripts/linkage.rs"
    body = files.get(path, b"").partition(b"fn linkage(")[2].split(b"\n    }", 1)[0]
    if b".query_row(" in body or re.search(rb"FROM\s+sessions\s+WHERE\s+id\s*=", body, re.I):
        yield f"{path}: batch linked session reads per database"


def self_test():
    path = "aethyme-broker/src/transcripts/linkage.rs"
    if not list(audit({path: b"fn linkage() { for link in links { conn.query_row(sql); } }"})):
        raise SystemExit("Per-session query accepted")
    if list(audit({path: b"fn linkage() { SELECT id FROM sessions WHERE id IN (...) }"})):
        raise SystemExit("Batch rejected")
