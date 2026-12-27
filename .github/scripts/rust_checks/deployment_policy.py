import re


def tree(files, module):
    """The module's file and every file split out of it."""
    return [(p, data) for p, data in sorted(files.items())
            if p == module + ".rs" or p.startswith(module + "/")]


def audit(files):
    for path, data in tree(files, "aethyme-enhance/src/local"):
        for duplicate in (b"fn is_executable(", b"aethyme-load-context.sh"):
            if duplicate in data:
                yield f"{path}: use shared deployment rules for executables and hook detection"


def self_test():
    if not list(audit({"aethyme-enhance/src/local.rs": b"fn is_executable(path: &str)"})):
        raise SystemExit("Duplicate executable policy was accepted")
    if not list(audit({"aethyme-enhance/src/local/write.rs": b"fn is_executable(path: &str)"})):
        raise SystemExit("Duplicate executable policy in a child module was accepted")
