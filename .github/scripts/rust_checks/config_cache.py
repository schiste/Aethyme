import re


def tree(files, module):
    """The module's file and every file split out of it."""
    return [(p, data) for p, data in sorted(files.items())
            if p == module + ".rs" or p.startswith(module + "/")]


HYGIENE = "aethyme-broker/src/mcp_config_hygiene"


def audit(files):
    for path, src in tree(files, HYGIENE):
        if re.search(rb"static\s+\w+\s*:\s*OnceLock<Mutex<HashMap|metadata\.modified\(\)", src):
            yield f"{path}: retain bounded content-keyed parses"


def self_test():
    for path in (HYGIENE + ".rs", HYGIENE + "/cache.rs"):
        for src in (b"static CACHE: OnceLock<Mutex<HashMap<PathBuf, Parsed>>>", b"metadata.modified()"):
            if not list(audit({path: src})):
                raise SystemExit("Unbounded or stamp-only config cache accepted")
    if list(audit({HYGIENE + ".rs": b"static CACHE: OnceLock<Mutex<ParseCache>>"})):
        raise SystemExit("Bounded parser rejected")
