"""Route NUL-delimited paths from a PR merge tree to bounded test jobs."""

import sys

EVAL = b"packages/aethyme-eval/"
RUST = b"packages/aethyme/rust/"
CI_TEST = RUST + b"crates/aethyme-testkit/tests/ci_validation.rs"
WINDOWS_CLI = RUST + b"crates/aethyme-cli/src/main_windows"


def selected(paths):
    jobs = set()
    for path in paths:
        if path.startswith(EVAL):
            jobs.add("evaluation")
            if path.startswith((
                EVAL + b"src/aethyme_eval/runner/",
                EVAL + b"src/aethyme_eval/shared/proc.py",
                EVAL + b"tests/test_runner_",
                EVAL + b"tests/test_shared_process_and_git.py",
            )):
                jobs.add("macos")
        # Exercise the native jobs when the dispatcher itself changes.
        if path == b".github/scripts/pr-regression.py":
            jobs.update(("contracts", "evaluation", "macos", "windows"))
        if path == b".github/workflows/pr-regression.yml":
            jobs.add("rust")
        if path in (
            CI_TEST, b".github/scripts/cargo_closure.py", b".github/scripts/test_cargo_closure.py"
        ) or path.startswith(
            (b".github/workflows/", b".github/actions/")
        ):
            jobs.add("contracts")
        elif path.startswith((RUST, b".cargo/")) or path in (
            b"Cargo.toml", b"Cargo.lock", b"rust-toolchain.toml",
            b"packages/aethyme/scripts/test-like-ci.sh",
        ):
            jobs.add("rust")
        if path.startswith(WINDOWS_CLI) or path == b"scripts/windows-release-smoke.ps1":
            jobs.add("windows")
    return jobs


if __name__ == "__main__":
    for job in sorted(selected(sys.stdin.buffer.read().split(b"\0"))):
        print(f"{job}=true")
