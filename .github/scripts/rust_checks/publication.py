import re


def audit(files):
    readme = "aethyme-enhance/src/readme.rs"
    if re.search(rb"fs::rename\(", files.get(readme, b"").split(b"fn publish(")[0]):
        yield f"{readme}: use publish to avoid clobbering concurrent creators"


def self_test():
    if not list(audit({"aethyme-enhance/src/readme.rs": b"fs::rename(&temp, &path)"})):
        raise SystemExit("Unconditional README publication was accepted")
