import re


def tree(files, module):
    """The module's file and every file split out of it."""
    return [(p, data) for p, data in sorted(files.items())
            if p == module + ".rs" or p.startswith(module + "/")]


def audit(files):
    for path, data in tree(files, "aethyme-enhance/src/readme"):
        if re.search(rb"fs::rename\(", data.split(b"fn publish(")[0]):
            yield f"{path}: use publish to avoid clobbering concurrent creators"


def self_test():
    if not list(audit({"aethyme-enhance/src/readme.rs": b"fs::rename(&temp, &path)"})):
        raise SystemExit("Unconditional README publication was accepted")
    if not list(audit({"aethyme-enhance/src/readme/files.rs": b"fs::rename(&temp, &path)"})):
        raise SystemExit("Unconditional publication in a child module was accepted")
