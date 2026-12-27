import re


def tree(files, module):
    """The module's file and every file split out of it."""
    return [(p, data) for p, data in sorted(files.items())
            if p == module + ".rs" or p.startswith(module + "/")]


def audit(files):
    for path, data in tree(files, "aethyme-enhance/src/local"):
        for function in (b"fn verify(", b"fn refuse_tracked_local_targets("):
            body = data.partition(function)[2].partition(b"\n}")[0]
            if b"expected_onboarding_files(" in body:
                yield f"{path}: use the path inventory for presence and tracking checks"


def self_test():
    if not list(audit({"aethyme-enhance/src/local.rs": b"fn verify() { expected_onboarding_files(repo) }"})):
        raise SystemExit("Full rendering for a path check was accepted")
    if not list(audit({"aethyme-enhance/src/local/verify.rs": b"fn verify() { expected_onboarding_files(repo) }"})):
        raise SystemExit("Full rendering in a child module was accepted")
