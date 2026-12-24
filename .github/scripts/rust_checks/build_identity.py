"""Only binary packages may embed Git state: it recompiles their whole package."""

import re

LIBRARIES = ("aethyme-broker/", "aethyme-engine/src/")
ENGINE_BINARY = "aethyme-engine/Cargo.toml"
# Matches env! and option_env!.
IDENTITY = re.compile(rb'env!\s*\(\s*"AETHYME_(?:BROKER_)?(?:GIT_|BUILD_DATE)')


def audit(files):
    for path, data in files.items():
        if not path.startswith(LIBRARIES) or path.startswith("aethyme-engine/src/bin/"):
            continue
        if path.endswith("/build.rs"):
            yield f"{path}: a build script here reruns the library; embed state in a binary"
        for match in IDENTITY.finditer(data):
            line = data.count(b"\n", 0, match.start()) + 1
            yield f"{path}:{line}: read aethyme_engine::build_identity::current() instead"
    manifest = files.get(ENGINE_BINARY, b"autolib = false")
    if b"[lib]" in manifest or not re.search(rb"(?m)^autolib = false$", manifest):
        yield f"{ENGINE_BINARY}: the library belongs to src/Cargo.toml, away from build.rs"


def self_test():
    engine = "aethyme-engine/src/daemon.rs"
    for bad in (
        {engine: b'env!("AETHYME_GIT_REVISION")'},
        {"aethyme-broker/src/version.rs": b'option_env!(\n  "AETHYME_BROKER_GIT_COMMIT")'},
        {engine: b'env!("AETHYME_BUILD_DATE")'},
        {"aethyme-broker/build.rs": b"fn main() {}"},
        {ENGINE_BINARY: b"[package]\n"},
        {ENGINE_BINARY: b"autolib = false\n[lib]\n"},
    ):
        if not list(audit(bad)):
            raise SystemExit(f"Git state in a library accepted: {bad}")
    if list(audit({
        "aethyme-engine/src/bin/cli.rs": b'env!("AETHYME_GIT_REVISION")',
        "aethyme-engine/build.rs": b"fn main() {}",
        "aethyme-cli/src/main_unix.rs": b'env!("AETHYME_BUILD_DATE")',
        engine: b'env!("CARGO_PKG_VERSION"); "AETHYME_GIT_TIMEOUT_SECS"',
        ENGINE_BINARY: b"[package]\nautolib = false\n",
    })):
        raise SystemExit("Binary-only identity rejected")
