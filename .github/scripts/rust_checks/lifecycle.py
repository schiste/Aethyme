import re


def audit(files):
    for path, source in files.items():
        if "/src/" not in path or not path.endswith(".rs") or b": bool" not in source or not (b"is_" in source or b"has_" in source):
            continue
        for body in re.findall(rb"\bstruct\s+\w+[^{;]*\{([^{}]*)\}", source):
            lifecycle = re.findall(rb"\b(?:is|has)_(?:pending|running|started|processing|processed|failed|completed|cancelled|canceled|finished|succeeded):\s*bool\b", body)
            if len(lifecycle) >= 3:
                yield f"{path}: represent mutually exclusive lifecycle states with an enum"


def self_test():
    if not list(audit({"demo/src/lib.rs": b"struct Job { is_pending: bool, is_running: bool, has_failed: bool }"})):
        raise SystemExit("Overlapping lifecycle flags were accepted")
