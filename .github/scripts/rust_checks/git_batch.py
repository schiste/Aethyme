import re


def audit(files):
    local = "aethyme-enhance/src/local.rs"
    if re.search(rb"ls-files.{1,24}--error-unmatch|check-ignore.{1,24}--quiet", files.get(local, b"")):
        yield f"{local}: batch tracked and ignored target lookups"


def self_test():
    if not list(audit({"aethyme-enhance/src/local.rs": b'["ls-files", "--error-unmatch"]'})):
        raise SystemExit("Per-target Git probes were accepted")
