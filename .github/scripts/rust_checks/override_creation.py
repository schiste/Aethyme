import re


def audit(files):
    modules = ("aethyme-enhance/src/repo_cli", "aethyme-enhance/src/skills")
    for path, data in sorted(files.items()):
        if not any(path == m + ".rs" or path.startswith(m + "/") for m in modules):
            continue
        if re.search(rb"\b(?:dest|dest_dir)\.exists\(\)[^{]*\{[^;]{0,400}(?:force|already exists)", data):
            yield f"{path}: claim initialization targets atomically"


def self_test():
    path = "aethyme-enhance/src/repo_cli.rs"
    if not list(audit({path: b'if dest.exists() && !force { return error("already exists"); }'})):
        raise SystemExit("Check before write accepted")
    child = "aethyme-enhance/src/repo_cli/init.rs"
    if not list(audit({child: b'if dest.exists() && !force { return error("already exists"); }'})):
        raise SystemExit("Check before write in a child module accepted")
    if list(audit({path: b"options.create_new(true).open(dest)"})):
        raise SystemExit("Exclusive creation rejected")
