"""Operator-owned offline CI entry point. Never run on the prompt path."""

import argparse
import hashlib
import json
import os
import subprocess
import sys
from pathlib import Path


def relevant(paths):
    if (
        not isinstance(paths, list)
        or not paths
        or any(
            not isinstance(p, str) or not p or p.startswith("/") or ".." in p.split("/")
            for p in paths
        )
    ):
        return True
    # Unknown/shared code must run. Skip only unambiguously unrelated issue templates.
    return any(not p.startswith(".github/ISSUE_TEMPLATE/") for p in paths)


def execute(config, path, output):

    scripts = Path(__file__).resolve().parent
    if config.get("scope") != "development" or not all(
        Path(config[k]).is_absolute()
        for k in ("repo", "binary", "manifest", "reference", "profile", "pins", "probe", "freeze")
    ):
        raise ValueError("expected absolute development pins")
    argv = [str(config[k]) for k in ("repo", "binary", "manifest", "reference", "profile", "pins")]
    command = [
        sys.executable,
        "-B",
        str(scripts / "check_replay.py"),
        "check",
        *argv,
        "--probe",
        config["probe"],
        "--sha256",
        config["pins_sha256"],
        "--output",
        str(output),
    ]
    if config["check_one_shot"]:
        command.append("--one-shot")
    proc = subprocess.run(command, capture_output=True, timeout=120)
    if proc.returncode not in (0, 2) or not proc.stdout:
        raise ValueError("replay did not produce evidence")
    record = {
        "replay": json.loads(proc.stdout),
        "config_sha256": hashlib.sha256(path).hexdigest(),
        "release_authorized": False,
    }
    for script in ("check_stages", "selection_experiment"):
        run = subprocess.run(
            [
                sys.executable,
                "-B",
                str(scripts / (script + ".py")),
                config["freeze"],
                str(output / "summary.json"),
                "--freeze-sha256",
                config["freeze_sha256"],
            ],
            capture_output=True,
            timeout=60,
            check=True,
        )
        record[script] = json.loads(run.stdout)
    with (output / "cycle.json").open("x") as f:
        json.dump(record, f, sort_keys=True)
    return record


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("config", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--changes", type=Path)
    parser.add_argument("--config-sha256", required=True)
    args = parser.parse_args()

    os.umask(0o077)
    raw = args.config.read_bytes()
    if hashlib.sha256(raw).hexdigest() != args.config_sha256:
        parser.error("config digest mismatch")
    if args.changes and not relevant(json.loads(args.changes.read_bytes())):
        print(json.dumps({"skipped": True, "qualifies": False}))
        return 0
    report = execute(json.loads(raw), raw, args.output)
    print(json.dumps(report, sort_keys=True))
    return 0 if report["replay"]["ok"] else 2


if __name__ == "__main__":
    raise SystemExit(main())
