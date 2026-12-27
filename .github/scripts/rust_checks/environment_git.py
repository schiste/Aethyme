"""One checked Git output path for generic environment commands."""

import re

ROOT = "aethyme-broker/src/environments/"
# The cache's specialized byte-oriented ls-files probe takes a fixed array.
# Match wrappers forwarding an argument slice, including renamed copies.
FORWARDED = re.compile(
    rb"\bgit_command\s*\(\s*\)\s*\.args\s*\(\s*&?\w+\s*\)"
    rb"\s*\.current_dir\s*\(\s*&?\w+\s*\)\s*\.output\s*\(\s*\)"
)


def audit(files):
    for path, data in files.items():
        if not path.startswith(ROOT) or not path.endswith(".rs"):
            continue
        if any(part.endswith(("_tests", "_tests.rs")) or part in {"tests", "tests.rs"}
               for part in path.split("/")):
            continue
        for match in FORWARDED.finditer(data):
            line = data.count(b"\n", 0, match.start()) + 1
            yield f"{path}:{line}: use environments::git_output or git_trimmed"


def self_test():
    path = ROOT + "shared/inputs.rs"
    duplicate = b"crate::git::git_command()\n.args(argv).current_dir(cwd).output()"
    if not list(audit({path: duplicate})):
        raise SystemExit("duplicate environment Git invocation accepted")
    allowed = {
        ROOT + "shared_tests.rs": duplicate,
        ROOT + "cache/input_digest.rs": duplicate.replace(b"argv", b'["ls-files", "-z"]'),
        path: b"crate::environments::git_output(worktree, args)?",
    }
    if list(audit(allowed)):
        raise SystemExit("legitimate environment Git call rejected")
