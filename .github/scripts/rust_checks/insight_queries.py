"""The insights report must not do per-PR session lookups."""
import re

MODULE = "aethyme-broker/src/cli/insights/assembly"
LOOKUP = re.compile(rb"\.\s*pull_request_sessions\s*\(")


def tree(files, module):
    """The module's file and every file split out of it."""
    return [(p, data) for p, data in sorted(files.items())
            if p == module + ".rs" or p.startswith(module + "/")]


def audit(files):
    for path, source in tree(files, MODULE):
        for match in LOOKUP.finditer(source):
            line = source.count(b"\n", 0, match.start()) + 1
            yield f"{path}:{line}: batch session links with the milestone read"


def self_test():
    for path in (MODULE + ".rs", MODULE + "/child.rs"):
        sample = {path: b"store\n    .pull_request_sessions (&repo, pr)?"}
        if len(list(audit(sample))) != 1 or list(audit({path: b"store.insight_pull_requests()?"})):
            raise SystemExit("insights query self-test failed")
