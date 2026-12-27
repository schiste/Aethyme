import re


def tree(files, module):
    """The module's file and every file split out of it."""
    return [(p, data) for p, data in sorted(files.items())
            if p == module + ".rs" or p.startswith(module + "/")]


def audit(files):
    for path, data in tree(files, "aethyme-broker/src/command_temp"):
        body = data.partition(b"fn a_finished_run_is_removed_when_empty_and_marked_otherwise(")[2].split(b"\n    }", 1)[0]
        if re.search(rb'"\s*sleep\s+[0-9]', body):
            yield f"{path}: exec the timeout process so the child handle can reap it"


def self_test():
    path = "aethyme-broker/src/command_temp.rs"
    prefix = b"fn a_finished_run_is_removed_when_empty_and_marked_otherwise() { "
    if not list(audit({path: prefix + b'"sleep 5"'})):
        raise SystemExit("Shell-owned grandchild accepted")
    if list(audit({path: prefix + b'"exec sleep 5"'})):
        raise SystemExit("Reapable child rejected")
    if not list(audit({"aethyme-broker/src/command_temp/finishing.rs": prefix + b'"sleep 5"'})):
        raise SystemExit("Shell-owned grandchild in a child module accepted")
