import re


def audit(files):
    for path, src in files.items():
        if not path.startswith("aethyme-quality/src/detectors/"):
            continue
        for body in src.split(b"fn ")[1:]:
            if b".find_iter(" in body and re.search(rb"Regex::new\(\s*&?format!", body):
                yield f"{path}: avoid compiling formatted patterns per match"


def self_test():
    path = "aethyme-quality/src/detectors/links.rs"
    if not list(audit({path: b'fn f() { for m in r.find_iter(s) { Regex::new(&format!("{m}")); } }'})):
        raise SystemExit("Per-match regex compilation accepted")
    if list(audit({path: b'fn init() { Regex::new(&format!("{p}")) } fn f() { r.find_iter(s); }'})):
        raise SystemExit("Cached detector initialization rejected")
