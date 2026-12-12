import re


def audit(files):
    path = "aethyme-broker/src/mcp/hub.rs"
    if path in files:
        src = files[path]
        fields = src.partition(b"struct UpstreamState {")[2].partition(b"\n}")[0]
        if re.search(rb"\b(?:starting|stopped|running)\s*:\s*bool\b", fields):
            yield f"{path}: use ProcessPhase for upstream lifetime"
        if re.search(rb"let status = child\.wait\(\);\s*upstream_exited", src):
            yield f"{path}: keep ownership through thread creation with PendingWaiter"


def self_test():
    path = "aethyme-broker/src/mcp/hub.rs"
    for bad in (b"struct UpstreamState { starting: bool, stopped: bool }", b"let status = child.wait(); upstream_exited()"):
        if not list(audit({path: bad})):
            raise SystemExit("Unmanaged hub lifetime accepted")
    if list(audit({path: b"struct UpstreamState { phase: ProcessPhase }"})):
        raise SystemExit("Explicit hub phase rejected")
