import re


def audit(files):
    local = "aethyme-enhance/src/local.rs"
    for duplicate in (b"fn is_executable(", b"aethyme-load-context.sh"):
        if duplicate in files.get(local, b""):
            yield f"{local}: use shared deployment rules for executables and hook detection"


def self_test():
    if not list(audit({"aethyme-enhance/src/local.rs": b"fn is_executable(path: &str)"})):
        raise SystemExit("Duplicate executable policy was accepted")
