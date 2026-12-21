"""Pinned local regression command. Keep labels out of the reader process."""

import argparse
import json
import os
import resource
import subprocess
import time
from pathlib import Path

if __package__:
    from .collect_retrieval import collect, validate_pair
    from .experiment_pins import artifact, digest, identity, resources
else:
    from collect_retrieval import collect, validate_pair
    from experiment_pins import artifact, digest, identity, resources


def changed(reference, run):
    validate_pair(reference, run)
    counts = dict.fromkeys(("revision", "status", "citations", "ranked"), 0)
    for task, record in reference["results"].items():
        for key in counts:
            counts[key] += int(record[key] != run["results"][task][key])
    return counts


def measure(args, files):
    def usage():
        return [resource.getrusage(k) for k in (resource.RUSAGE_SELF, resource.RUSAGE_CHILDREN)]

    before = usage()
    t = time.monotonic()
    run = collect(
        json.loads(files["manifest"].read_bytes()), files["binary"], args.repo, persistent=True
    )
    wall_ms = 1000 * (time.monotonic() - t)
    output = args.output / "candidate.json"
    output_sha = artifact(output, run)
    metrics = resources(before, usage(), wall_ms, output.stat().st_size)
    changes = changed(json.loads(files["reference"].read_bytes()), run)
    if args.one_shot:
        one = collect(json.loads(files["manifest"].read_bytes()), files["binary"], args.repo)
        if one != run:
            raise ValueError("one-shot and persistent results differ")
    return run, output_sha, metrics, changes


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("freeze", "check"))
    for name in ("repo", "binary", "manifest", "reference", "profile", "pins"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--sha256")
    parser.add_argument("--one-shot", action="store_true")
    parser.add_argument("--probe", type=Path)
    args = parser.parse_args()
    os.umask(0o077)
    names = ["manifest", "reference", "binary", "profile"]
    if args.probe:
        names.append("probe")
    files = {k: getattr(args, k).resolve(strict=True) for k in names}
    for path in (
        "check_replay",
        "experiment_pins",
        "collect_retrieval",
        "reader_transport",
        "reader_wire",
        "check_stages",
        "selection_experiment",
        "evaluation_cycle",
    ):
        files[path] = Path(__file__).with_name(path + ".py")
    pins = identity(args.repo, files)
    if args.action == "freeze":
        print(artifact(args.pins, pins))
        return 0
    if (
        not args.output
        or digest(args.pins) != args.sha256
        or json.loads(args.pins.read_bytes()) != pins
    ):
        parser.error("missing output or invalid experiment identity")
    args.output.mkdir(mode=0o700, parents=False, exist_ok=False)
    run, sha, metrics, changes = measure(args, files)
    if args.probe:
        with (args.output / "stages.jsonl").open("xb") as target:
            frames = b"".join(
                json.dumps({"question": task["question"], "revision": run["revision"]}).encode()
                + b"\n"
                for task in json.loads(args.manifest.read_bytes())["tasks"]
            )
            subprocess.run(
                [files["probe"]],
                cwd=args.repo,
                env={"AETHYME_KNOWLEDGE_K4": "1", "PATH": os.defpath},
                stdout=target,
                input=frames,
                timeout=60,
                check=True,
            )
    if pins != identity(args.repo, files):
        raise ValueError("inputs changed during run")
    over = [k for k, v in metrics.items() if v > pins["profile"][k]]
    summary = {
        "schema": "aethyme-replay/v1",
        "scope": "development",
        "pins": args.sha256,
        "candidate_sha256": sha,
        "tasks": len(run["results"]),
        "changes": changes,
        "one_shot_checked": args.one_shot,
        "resources": metrics,
        "over_budget": over,
        "stages_sha256": digest(args.output / "stages.jsonl") if args.probe else None,
        "ok": not any(changes.values()) and not over,
        "qualifies": False,
    }
    artifact(args.output / "summary.json", summary)
    print(json.dumps(summary))
    return 0 if summary["ok"] else 2


if __name__ == "__main__":
    raise SystemExit(main())
