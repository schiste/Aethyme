import re


def tree(files, module):
    """The module's file and every file split out of it."""
    return [(p, data) for p, data in sorted(files.items())
            if p == module + ".rs" or p.startswith(module + "/")]


def audit(files):
    for path, data in tree(files, "aethyme-broker/src/cli"):
        if re.search(rb"\b(\w+)\.is_some\(\)\s*=>\s*\{[^{}]{0,180}\b\1\.(?:unwrap|expect)\(", data):
            yield f"{path}: bind the validated command payload in dispatch"
    for path, data in tree(files, "aethyme-broker/src/gates"):
        if b"let _ = std::fs::write(&log_path" in data:
            yield f"{path}: report failed gate log writes"


def self_test():
    for name, bad in [("cli/mod", b"if batch.is_some() => { run(batch.unwrap()) }"),
                      ("cli/dispatch", b"if batch.is_some() => { run(batch.unwrap()) }"),
                      ("gates", b"let _ = std::fs::write(&log_path, data);")]:
        path = f"aethyme-broker/src/{name}.rs"
        if not list(audit({path: bad})):
            raise SystemExit(f"Unchecked submit operation accepted in {path}")
        if list(audit({path: b"SubmitMode::Batch(request) => run(request)?"})):
            raise SystemExit("Typed submit dispatch rejected")
    child = "aethyme-broker/src/gates/run_captured.rs"
    if not list(audit({child: b"let _ = std::fs::write(&log_path, data);"})):
        raise SystemExit("Unreported gate log write in a child module accepted")
