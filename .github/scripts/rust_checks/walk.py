import re


def tree(files, module):
    """The module's file and every file split out of it."""
    return [(p, data) for p, data in sorted(files.items())
            if p == module + ".rs" or p.startswith(module + "/")]


def audit(files):
    for path, data in tree(files, "aethyme-enhance/src/onboarding"):
        body = data.partition(b"fn collect_recursive(")[2].partition(b"\n}")[0]
        if b"collect_recursive(" in body:
            yield f"{path}: finish the directory iterator before descending"


def self_test():
    if not list(audit({"aethyme-enhance/src/onboarding.rs": b"fn collect_recursive() { collect_recursive() }"})):
        raise SystemExit("Recursive directory handle retention was accepted")
    if not list(audit({"aethyme-enhance/src/onboarding/snapshot/digest.rs": b"fn collect_recursive() { collect_recursive() }"})):
        raise SystemExit("Directory handle retention in a child module was accepted")
