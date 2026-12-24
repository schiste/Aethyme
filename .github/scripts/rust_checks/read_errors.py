import re


def tree(files, module):
    """The module's file and every file split out of it."""
    return [(p, data) for p, data in sorted(files.items())
            if p == module + ".rs" or p.startswith(module + "/")]


def audit(files):
    for path, data in tree(files, "aethyme-enhance/src/local"):
        if re.search(rb"read_to_string\([^)]*\)\s*\.(?:ok|unwrap_or_default)\(", data):
            yield f"{path}: only missing files may default to empty before a write"


def self_test():
    if not list(audit({"aethyme-enhance/src/local.rs": b"read_to_string(path).unwrap_or_default()"})):
        raise SystemExit("Suppressed local read errors were accepted")
    if not list(audit({"aethyme-enhance/src/local/write.rs": b"read_to_string(path).unwrap_or_default()"})):
        raise SystemExit("Suppressed read errors in a child module were accepted")
