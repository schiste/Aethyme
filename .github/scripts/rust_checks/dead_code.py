"""Keep unconditional dead-code diagnostics enabled in the CLI and graph indexer."""
import re

PREFIXES = ("aethyme-cli/src/", "aethyme-graph-indexer/src/")
ALLOW = re.compile(
    rb"(?m)^[ \t]*#!?\s*\[\s*allow\s*\(\s*(?:\w+\s*,\s*)*dead_code\s*[,)]"
)


def audit(files):
    for path, data in files.items():
        if not path.startswith(PREFIXES) or not path.endswith(".rs"):
            continue
        for match in ALLOW.finditer(data):
            line = data.count(b"\n", 0, match.start()) + 1
            yield f"{path}:{line}: remove the dead_code allowance and address any unused code"


def self_test():
    path = "aethyme-cli/src/commands/upgrade.rs"
    sample = {
        path: b"#![allow(dead_code)]\n  #[allow(\n unused_imports, dead_code,\n)]",
        "aethyme-graph-indexer/src/linker.rs": b"#[allow(dead_code)]",
        "aethyme-cli/tests/helper.rs": b"#[allow(dead_code)]",
        "aethyme-cli/src/main.rs": (
            b"// #[allow(dead_code)]\n#[cfg_attr(windows, allow(dead_code))]\n"
            b'#[allow(unused_imports, reason = "dead_code")]'
        ),
    }
    locations = [issue.split(": ", 1)[0] for issue in audit(sample)]
    if locations != [f"{path}:1", f"{path}:2", "aethyme-graph-indexer/src/linker.rs:1"]:
        raise SystemExit(f"Unexpected dead-code diagnostics: {locations}")


if __name__ == "__main__":
    # Fast local run. CI also loads this rule from the index with all other checks.
    import runpy
    import sys

    self_test()
    driver = runpy.run_path(".github/scripts/check-rust-reachability.py")
    files = {}
    for prefix in PREFIXES:
        entries = driver["staged_blobs"](driver["ROOT"] + prefix, r".+\.rs")
        files.update((prefix + path, data) for path, data in entries)
    errors = list(audit(files))
    for error in errors:
        print(driver["ROOT"] + error, file=sys.stderr)
    sys.exit(bool(errors))
