"""Command line: ``run`` a scorecard, or ``compare`` two result files."""

from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from . import catalogue, compare, pins, report
from .engines import parse_engine
from .runner import run_repo

PACKAGE = Path(__file__).resolve().parent.parent
SUITES = ("code", "doc-explore", "doc-scan", "doc-tracked", "brief")
LARGE_FILES = 5000


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(prog="python3 -B -m scorecard", description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    run = commands.add_parser("run")
    run.add_argument("--engine", action="append", required=True, metavar="LABEL=PATH", help="oldest first")
    run.add_argument("--work", type=Path, required=True, help="clones and caches; needs several GB")
    run.add_argument("--pinned", type=Path, help="pinned clones (default: WORK/pinned)")
    run.add_argument("--doc-questions", type=Path, help="private; enables document and brief suites")
    run.add_argument("--source", action="append", default=[], metavar="NAME=PATH")
    run.add_argument("--sources-root", action="append", type=Path, default=[])
    run.add_argument("--remote-base", default="", help="fetch a pin that no local repository holds")
    run.add_argument("--repo", action="append", default=[], help="only these repositories")
    run.add_argument("--suite", action="append", choices=SUITES, help="only these suites")
    run.add_argument("--jobs", type=int, default=1, choices=(1, 2), help="repositories at once")
    run.add_argument("--publisher", help="engine label that publishes catalogues (default: last)")
    run.add_argument("--out", type=Path, default=PACKAGE / "scorecard" / "results")
    run.add_argument("--name", default=dt.date.today().isoformat(), help="result file stem")
    run.add_argument("--compare", type=Path, help="a previous result JSON")
    other = commands.add_parser("compare")
    other.add_argument("old", type=Path)
    other.add_argument("new", type=Path)
    for each in (run, other):
        each.add_argument("--old-label", help="default: the last engine of the old file")
    other.add_argument("--new-label", help="default: the last engine of the new file")
    return parser.parse_args(argv)


def prepare_jobs(args: argparse.Namespace) -> tuple[list[dict], dict]:
    """Verify every clone before any run; build catalogues for the brief suite."""
    code = [json.loads(line) for line in (PACKAGE / "devset" / "questions.jsonl").open(encoding="utf-8")]
    documents, digest = [], ""
    if args.doc_questions:
        if not args.doc_questions.is_file():
            raise SystemExit(f"document questions not found: {args.doc_questions}")
        raw = args.doc_questions.read_bytes()
        documents = [json.loads(line) for line in raw.decode().splitlines() if line.strip()]
        digest = hashlib.sha256(raw).hexdigest()[:12]
    else:
        print("No --doc-questions file: document search and brief suites are skipped.", file=sys.stderr)
    suites = [s for s in SUITES if (args.suite is None or s in args.suite) and (s == "code" or documents)]
    names = sorted({q["repo"] for q in code + documents})
    if unknown := set(args.repo) - set(names):
        raise SystemExit(f"unknown --repo: {', '.join(sorted(unknown))}")
    names = [n for n in names if not args.repo or n in args.repo]
    work = args.work.resolve()
    pinned = (args.pinned or work / "pinned").resolve()
    engines = [parse_engine(spec, work / "cache") for spec in args.engine]
    roots = args.sources_root or [Path.home() / "Repositories"]
    sources = dict(item.split("=", 1) for item in args.source)
    files = {n: pins.prepare(n, pinned, sources, roots, args.remote_base) for n in names}
    helps = {
        e.label: subprocess.run([str(e.router), "knowledge", "--help"], env=e.env, capture_output=True,
                                text=True, check=False).stdout
        for e in engines if e.router.is_file()
    }
    readers = [e for e in engines if "brief <task>" in helps.get(e.label, "")]
    publishers = [e for e in readers if "publish --allow-write" in helps[e.label]]
    if args.publisher:
        publishers = [e for e in publishers if e.label == args.publisher]
    if "brief" in suites and not publishers:
        print("No engine here can publish a catalogue: the brief suite is skipped.", file=sys.stderr)
        suites.remove("brief")
    jobs = []
    for name in sorted(names, key=lambda n: -files[n]):
        job = {"name": name, "large": files[name] > LARGE_FILES, "engines": engines, "suites": suites}
        job.update(repo=pinned / name, clone=work / "brief" / name, brief_engines=readers)
        job["code"] = [q for q in code if q["repo"] == name]
        job["documents"] = [q for q in documents if q["repo"] == name]
        job["catalogue"] = []
        if "brief" in suites and job["documents"]:
            job["catalogue"] = catalogue.build(publishers[-1], job["repo"], work)
        jobs.append(job)
    meta = {
        "schema": "aethyme-scorecard-v1", "date": dt.date.today().isoformat(),
        "engines": [
            {"label": e.label, "version": subprocess.check_output([str(e.binary), "--version"], text=True).strip()}
            for e in engines
        ],
        "brief_engines": [e.label for e in readers] if "brief" in suites else [],
        "publisher": publishers[-1].label if "brief" in suites else "",
        "doc_questions_sha256": digest, "jobs": args.jobs, "repos": files,
        "catalogue_records": {j["name"]: len(j["catalogue"]) for j in jobs if j["catalogue"]},
    }
    return jobs, meta


def main(argv: list[str] | None = None) -> int:
    args = parse_args(sys.argv[1:] if argv is None else argv)
    lines, fell = [], False
    if args.command == "run":
        jobs, result = prepare_jobs(args)
        with ThreadPoolExecutor(args.jobs) as pool:
            result["records"] = [r for records in pool.map(run_repo, jobs) for r in records]
        result["summary"] = report.summarize(result["records"])
        lines = [f"# Search scorecard {args.name}", ""]
        lines += [f"- {e['label']}: `{e['version']}`" for e in result["engines"]]
        lines += [f"- repositories: {len(result['repos'])}, at once: {args.jobs}", ""]
        lines += report.tables(result["summary"])
        labels = [e["label"] for e in result["engines"]]
        baselines = [(result, label, labels[-1]) for label in labels[:-1]]
        if args.compare:
            old = json.loads(args.compare.read_text(encoding="utf-8"))
            if old["doc_questions_sha256"] != result["doc_questions_sha256"]:
                lines += ["The document question set differs from the previous run.", ""]
            baselines.append((old, args.old_label or old["engines"][-1]["label"], labels[-1]))
    else:
        old, result = (json.loads(p.read_text(encoding="utf-8")) for p in (args.old, args.new))
        new_label = args.new_label or result["engines"][-1]["label"]
        baselines = [(old, args.old_label or old["engines"][-1]["label"], new_label)]
    for old, old_label, new_label in baselines:
        outcome = compare.compare(old["records"], result["records"], old_label, new_label)
        lines += report.comparison(outcome, old_label, new_label)
        fell = fell or any(d["flag"].startswith("FELL") for d in outcome.values())
    text = "\n".join(lines)
    if args.command == "run":
        args.out.mkdir(parents=True, exist_ok=True)
        compact = json.dumps(result, separators=(",", ":")).replace('},{"suite"', '},\n{"suite"')
        (args.out / f"{args.name}.json").write_text(compact + "\n", encoding="utf-8")
        (args.out / f"{args.name}.md").write_text(text, encoding="utf-8")
    print(text)
    return int(fell)


if __name__ == "__main__":
    sys.exit(main())
