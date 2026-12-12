import re


def audit(files):
    path = "aethyme-broker/src/command_temp.rs"
    body = files.get(path,b"").partition(b"fn a_finished_run_is_removed_when_empty_and_marked_otherwise(")[2].split(b"\n    }", 1)[0]
    if re.search(rb'"\s*sleep\s+[0-9]', body):
        yield f"{path}: exec the timeout process so the child handle can reap it"


def self_test():
    path = "aethyme-broker/src/command_temp.rs"
    prefix = b"fn a_finished_run_is_removed_when_empty_and_marked_otherwise() { "
    if not list(audit({path: prefix + b'"sleep 5"'})):
        raise SystemExit("Shell-owned grandchild accepted")
    if list(audit({path: prefix + b'"exec sleep 5"'})):
        raise SystemExit("Reapable child rejected")
