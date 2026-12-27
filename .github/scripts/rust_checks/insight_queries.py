"""The insights report must not do per-PR session lookups."""
import re

PATH = "aethyme-broker/src/cli/insights/assembly.rs"
LOOKUP = re.compile(rb"\.\s*pull_request_sessions\s*\(")


def audit(files):
    source = files.get(PATH, b"")
    for match in LOOKUP.finditer(source):
        line = source.count(b"\n", 0, match.start()) + 1
        yield f"{PATH}:{line}: batch session links with the milestone read"


def self_test():
    sample = {PATH: b"store\n    .pull_request_sessions (&repo, pr)?"}
    if len(list(audit(sample))) != 1 or list(audit({PATH: b"store.insight_pull_requests()?"})):
        raise SystemExit("insights query self-test failed")
