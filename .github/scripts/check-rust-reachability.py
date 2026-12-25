"""Conservative Rust checks on the Git index. Run after staging, before Cargo."""
import os
import argparse
import re
import subprocess
import sys
import tomllib

ROOT = "packages/aethyme/rust/crates/"
EXPORT = re.compile(rb"(?m)^[ \t]*pub (?:async |unsafe |const )?(?:fn|struct|enum|type|trait|const|static) (\w+)")
PATH = re.compile(rb'#\[path\s*=\s*"([^"]+\.rs)"\]')


def staged_blobs(root, pattern):
    # One batch avoids thousands of worktree reads on external volumes.
    entries = subprocess.check_output(["git", "ls-files", "-sz", "--", root])
    files = {}
    for entry in entries.split(b"\0"):
        if not entry:
            continue
        meta, path = entry.split(b"\t", 1)
        relative = os.fsdecode(path)[len(root):]
        if re.fullmatch(pattern, relative):
            mode, oid, stage = meta.split()
            if stage != b"0" or mode not in {b"100644", b"100755"}:
                raise SystemExit(f"Expected resolved regular file: {root}{relative}")
            files[relative] = oid
    if not files:
        raise SystemExit("No staged files under " + root + ". Run from the repository root.")
    batch = subprocess.check_output(["git", "cat-file", "--batch"],
                                    input=b"\n".join(files.values()) + b"\n")
    offset = 0
    for path, oid in files.items():
        end = batch.index(b"\n", offset)
        found, kind, size = batch[offset:end].split()
        if found != oid or kind != b"blob":
            raise ValueError(f"Expected blob for {path}")
        offset = end + 1 + int(size)
        yield path, batch[end + 1:offset]
        offset += 1


def staged_files():
    return staged_blobs(ROOT, r"[^/]+/((?:src/)?Cargo\.toml|build\.rs|(?:src|tests|examples|benches)/.+\.rs)")


def staged_rules():
    # A partially staged rule must run exactly the version CI will load.
    root = ".github/scripts/rust_checks/"
    for name, data in staged_blobs(root, r"[\w-]+\.py"):
        path = root + name
        rule = {"__file__": path, "__name__": name[:-3]}
        exec(compile(data, path, "exec"), rule)
        rule["self_test"]()
        yield rule["audit"]


def redundant_dev_dependencies(config):
    """Only unconditional, identical requirements provide the same test dependency."""
    regular = config.get("dependencies", {})
    for name, spec in config.get("dev-dependencies", {}).items():
        if regular.get(name) == spec and not (isinstance(spec, dict) and spec.get("optional")):
            yield name


def audit(files):
    for path, data in sorted(files.items()):
        if (path in ("aethyme-broker/src/object_store.rs", "aethyme-broker/src/environments/prebuild.rs")
                or path.startswith(("aethyme-broker/src/object_store/",
                                    "aethyme-broker/src/environments/prebuild/"))) \
                and re.search(rb"\benv::var(?:_os)?\s*\(\s*(?:MAINTENANCE_ENV|\x22AETHYME_PREBUILD_NUDGE\x22)", data):
            yield f"{path}: parse job switches through background_config"
    for path, data in sorted(files.items()):
        if (path == "aethyme-enhance/src/pyjson.rs" or path.startswith("aethyme-enhance/src/pyjson/")) \
                and re.search(rb"<<\s*10\s*\)\s*as\s+u32", data):
            yield f"{path}: widen surrogate offsets before shifting"
    rust = {p: data for p, data in files.items() if p.endswith(".rs")}
    manifests = {p: tomllib.loads(data.decode()) for p, data in files.items()
                 if p.endswith("/Cargo.toml")}
    private = {p.split("/")[0] for p, config in manifests.items()
               if config["package"].get("publish") is False}

    # Search internal crates and integration tests first, where callers cluster.
    def priority(p):
        return (p.split("/")[0] not in private, "/tests/" not in p, len(rust[p]))

    workspace = b"\n".join(rust[p] for p in sorted(rust, key=priority))
    for path, config in manifests.items():
        crate = path.split("/")[0] + "/"
        sources = {p: s for p, s in rust.items() if p.startswith(crate)}
        # Some binaries compile sibling crates' source modules directly, and
        # such a module may name its own children by path.
        pending = list(sources.items())
        for p, data in pending:
            for relative in PATH.findall(data):
                target = os.path.normpath(os.path.join(os.path.dirname(p), os.fsdecode(relative)))
                if target in rust and target not in sources:
                    sources[target] = rust[target]
                    pending.append((target, rust[target]))
        code = b"\n".join(sorted(sources.values(), key=len))
        for name in redundant_dev_dependencies(config):
            yield f"{path}: redundant dev-dependency {name}"
        for table in [config, *config.get("target", {}).values()]:
            for section in ("dependencies", "dev-dependencies", "build-dependencies"):
                for dep in table.get(section, {}):
                    name = dep.replace("-", "_").encode()
                    if name + b"::" in code:
                        continue
                    # Aliases, trait imports and explicit extern declarations.
                    if not re.search(rb"\b(?:use|extern\s+crate)\s+" + re.escape(name) + rb"\b", code):
                        yield f"{path}: unused {section} entry {dep}"

        # Published APIs can have downstream users. Only reject names with
        # no second occurrence anywhere, including tests and macro inputs.
        if crate[:-1] not in private:
            continue
        for p, data in sources.items():
            if not p.startswith(crate + "src/"):
                continue
            for match in EXPORT.finditer(data):
                name = match[1]
                first = workspace.find(name)
                if workspace.find(name, first + 1) < 0:
                    line = data.count(b"\n", 0, match.start()) + 1
                    yield f"{p}:{line}: unused export {name.decode()}"


def self_test():
    nested = {"a/Cargo.toml": b'[package]\nname = "a"\n[dependencies]\ndep = "1"\n',
              "a/src/main.rs": b'#[path = "../../b/src/m.rs"]\nmod m;',
              "b/src/m.rs": b'#[path = "m/child.rs"]\nmod child;',
              "b/src/m/child.rs": b"dep::call();"}
    if list(audit(nested)):
        raise SystemExit("A dependency used by a sibling module's child was reported unused")
    nested["b/src/m/child.rs"] = b""
    if not list(audit(nested)):
        raise SystemExit("An unused dependency was accepted")
    if not list(audit({"aethyme-enhance/src/pyjson.rs": b"(offset << 10) as u32"})):
        raise SystemExit("Late surrogate widening was accepted")
    if not list(audit({"aethyme-enhance/src/pyjson/parse/scalars.rs": b"(offset << 10) as u32"})):
        raise SystemExit("Late surrogate widening in a child module was accepted")
    if not list(audit({"aethyme-broker/src/object_store.rs": b"std::env::var(MAINTENANCE_ENV)"})):
        raise SystemExit("Unparsed background switch was accepted")
    if not list(audit({"aethyme-broker/src/object_store/maintenance.rs":
                       b"std::env::var(MAINTENANCE_ENV)"})):
        raise SystemExit("Unparsed background switch in an object store child was accepted")
    if not list(audit({"aethyme-broker/src/environments/prebuild/registration.rs":
                       b"std::env::var_os(\x22AETHYME_PREBUILD_NUDGE\x22)"})):
        raise SystemExit("Unparsed background switch in a child module was accepted")
    duplicate = {
        "dependencies": {"shared": {"workspace": True}, "extra": "1"},
        "dev-dependencies": {"shared": {"workspace": True},
                             "extra": {"version": "1", "features": ["derive"]},
                             "only_for_tests": "1"},
    }
    if list(redundant_dev_dependencies(duplicate)) != ["shared"]:
        raise SystemExit("Incorrect classification of overlapping dev-dependencies")
    sample = {
        "api/Cargo.toml": b'[package]\nname="api"',
        "api/src/lib.rs": b"pub fn downstream_api() {}",
        "api/src/shared.rs": b"fn helper() { live_dep::call(); }",
        "kit/Cargo.toml": b'[package]\npublish=false\n[dependencies]\nlive-dep="1"\nunused="1"',
        "kit/src/lib.rs": (b'#[path = "../../api/src/shared.rs"] mod shared;\n'
                           b"pub fn unused_helper() {}\npub fn tested() {}"),
        "kit/tests/check.rs": b"fn check() { kit::tested(); }",
    }
    errors = list(audit(sample))
    if errors != ["kit/Cargo.toml: unused dependencies entry unused",
                  "kit/src/lib.rs:2: unused export unused_helper"]:
        raise SystemExit(f"Unexpected reachability diagnostics: {errors}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true", help="run synthetic controls only")
    args = parser.parse_args()
    self_test()
    rules = list(staged_rules())
    if args.self_test:
        print(f"Reachability and {len(rules)} staged rule suites passed")
        sys.exit(0)
    files = dict(staged_files())
    errors = list(audit(files))
    for check in rules:
        errors.extend(check(files))
    for error in errors:
        print(ROOT + error, file=sys.stderr)
    sys.exit(bool(errors))
