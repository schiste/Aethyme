import re


def tree(files, module):
    """The module's file and every file split out of it."""
    return [(p, data) for p, data in sorted(files.items())
            if p == module + ".rs" or p.startswith(module + "/")]


def audit(files):
    for module in ("aethyme-enhance/src/agents", "aethyme-enhance/src/onboarding"):
        for path, data in tree(files, module):
            if re.search(rb"payload\.as_object\(\)\s*\.(?:unwrap|expect)\(", data):
                yield f"{path}: bind the override object at the parse boundary"


def self_test():
    if not list(audit({"aethyme-enhance/src/agents.rs": b"payload.as_object().unwrap()"})):
        raise SystemExit("Unchecked override access was accepted")
    if not list(audit({"aethyme-enhance/src/onboarding/overrides.rs": b"payload.as_object().unwrap()"})):
        raise SystemExit("Unchecked override access in a child module was accepted")
