import re


def audit(files):
    walk = "aethyme-enhance/src/onboarding.rs"
    body = files.get(walk, b"").partition(b"fn collect_recursive(")[2].partition(b"\n}")[0]
    if b"collect_recursive(" in body:
        yield f"{walk}: finish the directory iterator before descending"


def self_test():
    if not list(audit({"aethyme-enhance/src/onboarding.rs": b"fn collect_recursive() { collect_recursive() }"})):
        raise SystemExit("Recursive directory handle retention was accepted")
