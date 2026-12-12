import re


def audit(files):
    for path in ("aethyme-enhance/src/agents.rs", "aethyme-enhance/src/onboarding.rs"):
        if re.search(rb"payload\.as_object\(\)\s*\.(?:unwrap|expect)\(", files.get(path, b"")):
            yield f"{path}: bind the override object at the parse boundary"


def self_test():
    if not list(audit({"aethyme-enhance/src/agents.rs": b"payload.as_object().unwrap()"})):
        raise SystemExit("Unchecked override access was accepted")
