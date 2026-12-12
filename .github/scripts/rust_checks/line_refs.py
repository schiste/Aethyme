import re


def audit(files):
    path = "aethyme-engine/src/explore/source_fallback.rs"
    if re.search(rb"line_refs\s*:\s*Vec<serde_json::Value>|\[\x22(?:end_)?line\x22\]\.as_u64\(\)\.unwrap_or", files.get(path,b"")):
        yield f"{path}: keep ranking ranges typed through serialization"


def self_test():
    path = "aethyme-engine/src/explore/source_fallback.rs"
    if not list(audit({path: b'row["line"].as_u64().unwrap_or(0)'})):
        raise SystemExit("Internal default line accepted")
    if list(audit({path: b"let line_refs: Vec<LineRef> = vec![];"})):
        raise SystemExit("Typed ranges rejected")
