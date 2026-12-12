import re


def audit(files):
    local = "aethyme-enhance/src/local.rs"
    for function in (b"fn verify(", b"fn refuse_tracked_local_targets("):
        body = files.get(local, b"").partition(function)[2].partition(b"\n}")[0]
        if b"expected_onboarding_files(" in body:
            yield f"{local}: use the path inventory for presence and tracking checks"


def self_test():
    if not list(audit({"aethyme-enhance/src/local.rs": b"fn verify() { expected_onboarding_files(repo) }"})):
        raise SystemExit("Full rendering for a path check was accepted")
