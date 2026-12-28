#!/usr/bin/env bash
# Tests macos-specific-tests.py: which tests a new piece of Mac code gates, and
# that the modules left to the background suite still exist.
set -euo pipefail

script_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/macos-specific-tests.XXXXXX")
trap 'rm -rf "$work"' EXIT

PYTHONDONTWRITEBYTECODE=1 python3 - "$script_dir" "$work" <<'PY'
import importlib.util, sys
from pathlib import Path

scripts, work = Path(sys.argv[1]), Path(sys.argv[2])
spec = importlib.util.spec_from_file_location("mac", scripts / "macos-specific-tests.py")
mac = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mac)

real = mac.selection(mac.CRATES)
# Every background module is a real one, so a rename cannot leave a stale entry.
for crate, module in mac.BACKGROUND:
    path = module.replace("::", "/")
    assert any(
        (mac.CRATES / crate / kind / f"{path}.rs").exists() for kind in ("src", "tests")
    ), f"{module} is gone; drop it from BACKGROUND"
for name in mac.RENAMED:
    assert (mac.CRATES / "aethyme-broker/src" / f"{name}.rs").exists(), name

cfg = '#[cfg(target_os = "macos")]\n'
files = {
    "aethyme-broker/src/new_mac/deep.rs": cfg + "fn f() {}\n",
    "aethyme-broker/src/portable.rs": "fn f() {}\n",
    "aethyme-broker/tests/new_cli.rs": cfg + "fn f() {}\n",
    "aethyme-broker/tests/shared_cli.rs": cfg + "fn f() {}\n",
    "aethyme-broker/tests/it.rs": "mod shared_cli;\n",
    "aethyme-broker/src/gc/tests/lane.rs": cfg + "#[test]\nfn only_here() {}\n#[test]\nfn anywhere() {}\n",
    "aethyme-broker/src/lib.rs": cfg + "mod x;\n",
}
for name, text in files.items():
    (work / name).parent.mkdir(parents=True, exist_ok=True)
    (work / name).write_text(text)
try:
    mac.selection(work)
except SystemExit as stop:
    assert "only 4 macOS modules" in str(stop), stop
else:
    raise AssertionError("an almost empty selection must fail, not pass")
for number in range(100):
    (work / f"aethyme-broker/src/m{number}.rs").write_text(cfg)
found = mac.selection(work)
assert found["aethyme-broker", "new_mac::deep"] == "(package(=aethyme-broker) & test(/^new_mac::deep::/))"
assert found["aethyme-broker", "new_cli"] == "binary_id(=aethyme-broker::new_cli)"
assert found["aethyme-broker", "shared_cli"] == "(binary_id(=aethyme-broker::it) & test(/^shared_cli::/))"
assert ("aethyme-broker", "only_here") in found and ("aethyme-broker", "anywhere") not in found
assert ("aethyme-broker", "portable") not in found
print(f"ok: {len(real)} macOS modules and tests selected")
PY
