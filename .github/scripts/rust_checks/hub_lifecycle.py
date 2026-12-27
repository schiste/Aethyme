import re


def tree(files, module):
    """The module's file and every file split out of it."""
    return [(p, data) for p, data in sorted(files.items())
            if p == module + ".rs" or p.startswith(module + "/")]


HUB = "aethyme-broker/src/mcp/hub"


def audit(files):
    for path, src in tree(files, HUB):
        fields = src.partition(b"struct UpstreamState {")[2].partition(b"\n}")[0]
        if re.search(rb"\b(?:starting|stopped|running)\s*:\s*bool\b", fields):
            yield f"{path}: use ProcessPhase for upstream lifetime"
        if re.search(rb"let status = child\.wait\(\);\s*upstream_exited", src):
            yield f"{path}: keep ownership through thread creation with PendingWaiter"


def self_test():
    for path in (HUB + ".rs", HUB + "/state.rs"):
        for bad in (b"struct UpstreamState { starting: bool, stopped: bool }\n}", b"let status = child.wait(); upstream_exited()"):
            if not list(audit({path: bad})):
                raise SystemExit("Unmanaged hub lifetime accepted")
    if list(audit({HUB + ".rs": b"struct UpstreamState { phase: ProcessPhase }"})):
        raise SystemExit("Explicit hub phase rejected")
