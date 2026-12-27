import re


def tree(files, module):
    """The module's file and every file split out of it."""
    return [(p, data) for p, data in sorted(files.items())
            if p == module + ".rs" or p.startswith(module + "/")]


def audit(files):
    for path, src in tree(files, "aethyme-broker/src/init"):
        yield from audit_file(path, src)


def audit_file(path, src):
    for name in (b"check_gitignore_contract", b"ensure_gitignore_block", b"ensure_file"):
        body = src.partition(b"fn " + name + b"(")[2].partition(b"\n}")[0]
        if re.search(rb"read_to_string\([^;]+?\)\s*\.(?:ok|unwrap_or_default)\(", body):
            yield f"{path}: distinguish missing from unreadable scaffolding"
        if name == b"ensure_file" and re.search(rb"\b(?:fs::)?write\s*\(", body):
            yield f"{path}: publish scaffolding without replacing concurrent additions"


def self_test():
    path = "aethyme-broker/src/init.rs"
    for source in (b"fn ensure_file() { fs::write(path, draft) }", b"fn ensure_gitignore_block() { read_to_string(path).ok() }"):
        if not list(audit({path: source})):
            raise SystemExit("Unsafe scaffolding accepted")
    if list(audit({path: b"fn ensure_file() { publish_new(path, draft) }"})):
        raise SystemExit("Create-only scaffolding rejected")
    child = "aethyme-broker/src/init/files.rs"
    if not list(audit({child: b"fn ensure_file() { fs::write(path, draft) }"})):
        raise SystemExit("Unsafe scaffolding in a child module accepted")
