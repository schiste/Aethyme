import re


def audit(files):
    for name in ("repo_cli", "skills"):
        path = f"aethyme-enhance/src/{name}.rs"
        if re.search(rb"\b(?:dest|dest_dir)\.exists\(\)[^{]*\{[^;]{0,400}(?:force|already exists)", files.get(path,b"")):
            yield f"{path}: claim initialization targets atomically"


def self_test():
    path = "aethyme-enhance/src/repo_cli.rs"
    if not list(audit({path: b'if dest.exists() && !force { return error("already exists"); }'})):
        raise SystemExit("Check before write accepted")
    if list(audit({path: b"options.create_new(true).open(dest)"})):
        raise SystemExit("Exclusive creation rejected")
