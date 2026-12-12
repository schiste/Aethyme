import re


def audit(files):
    local = "aethyme-enhance/src/local.rs"
    if re.search(rb"read_to_string\([^)]*\)\s*\.(?:ok|unwrap_or_default)\(", files.get(local, b"")):
        yield f"{local}: only missing files may default to empty before a write"


def self_test():
    if not list(audit({"aethyme-enhance/src/local.rs": b"read_to_string(path).unwrap_or_default()"})):
        raise SystemExit("Suppressed local read errors were accepted")
