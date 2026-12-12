import re


def audit(files):
    path = "aethyme-engine/src/daemon.rs"
    src = files.get(path, b"")
    body = src.partition(b"fn handle_request(")[2].partition(b"\n}")[0]
    if re.search(rb"filter_map\([^\n]*as_str\(|as_u64\(\)[^;\n]*as usize", body):
        yield f"{path}: validate complete batches and use checked limits"


def self_test():
    path = "aethyme-engine/src/daemon.rs"
    for src in (b"v.filter_map(|k| k.as_str())", b"v.as_u64().unwrap_or(20) as usize"):
        if not list(audit({path: b"fn handle_request() { " + src + b" }"})):
            raise SystemExit("Lossy batch parsing accepted")
    if list(audit({path: b"fn handle_request() { batch_keys(request, field)? }"})):
        raise SystemExit("Validated batch rejected")
