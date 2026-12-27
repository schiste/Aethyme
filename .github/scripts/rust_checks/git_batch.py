import re


def tree(files, module):
    """The module's file and every file split out of it."""
    return [(p, data) for p, data in sorted(files.items())
            if p == module + ".rs" or p.startswith(module + "/")]


def audit(files):
    for path, data in tree(files, "aethyme-enhance/src/local"):
        if re.search(rb"ls-files.{1,24}--error-unmatch|check-ignore.{1,24}--quiet", data):
            yield f"{path}: batch tracked and ignored target lookups"


def self_test():
    if not list(audit({"aethyme-enhance/src/local.rs": b'["ls-files", "--error-unmatch"]'})):
        raise SystemExit("Per-target Git probes were accepted")
    if not list(audit({"aethyme-enhance/src/local/verify.rs": b'["ls-files", "--error-unmatch"]'})):
        raise SystemExit("Per-target Git probes in a child module were accepted")
