import re


def audit(files):
    path = "aethyme-broker/src/mcp_config_hygiene.rs"
    if re.search(rb"static\s+\w+\s*:\s*OnceLock<Mutex<HashMap|metadata\.modified\(\)", files.get(path, b"")):
        yield f"{path}: retain bounded content-keyed parses"


def self_test():
    path = "aethyme-broker/src/mcp_config_hygiene.rs"
    for src in (b"static CACHE: OnceLock<Mutex<HashMap<PathBuf, Parsed>>>", b"metadata.modified()"):
        if not list(audit({path: src})):
            raise SystemExit("Unbounded or stamp-only config cache accepted")
    if list(audit({path: b"static CACHE: OnceLock<Mutex<ParseCache>>"})):
        raise SystemExit("Bounded parser rejected")
