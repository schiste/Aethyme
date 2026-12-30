"""Run every suite for one repository, interleaving the engines on each question."""

from __future__ import annotations

from pathlib import Path

from . import search, text
from .engines import Engine, load_heldout
from .metrics import judge

HELDOUT = load_heldout()


def explore(engine: Engine, repo: Path, question: str) -> tuple:
    result = HELDOUT.run_explore(str(engine.binary), repo, question, engine.env)
    spans = result.get("spans") or {}
    items = [(path, spans.get(path, [])) for path in result["paths"]]
    return items, result["wall_seconds"], result.get("error") or ""


def ask(engine: Engine, suite: str, repo: Path, clone: Path, question: str) -> tuple:
    if suite in ("code", "doc-explore"):
        return explore(engine, repo, question)
    if suite in ("code-text", "doc-text"):
        return text.run_text(engine, repo, question)
    if suite == "brief":
        return search.run_brief(engine, clone, question)
    return search.run_search(engine, suite, repo, question)[:3]


def run_question(job: dict, suite: str, number: int, question: dict) -> list[dict]:
    """One record per engine. The starting engine rotates so drift hits all alike."""
    if suite.startswith("code"):
        truth = HELDOUT.answer_ranges(question["answers"], False)
        # No primary marker means primary (heldout ``answer_is_primary``).
        primary = HELDOUT.answer_ranges(question["answers"], True)
    else:
        truth = primary = {question["path"]: [(question["start"], question["end"])]}
    covering = 0
    if suite == "brief":
        covering = sum(
            c["path"] == question["path"]
            and c["first"] <= question["end"]
            and c["last"] >= question["start"]
            for c in job["catalogue"]
        )
    engines = job["brief_engines"] if suite == "brief" else job["engines"]
    start = number % len(engines) if engines else 0
    records = []
    for engine in engines[start:] + engines[:start]:
        items, wall, error = ask(engine, suite, job["repo"], job["clone"], question["question"])
        record = {"suite": suite, "repo": job["name"], "large": job["large"], "id": question["id"]}
        record.update(label=engine.label, wall=round(wall, 3), error=error)
        record.update(judge(items, truth, suite != "brief", primary))
        if suite == "brief":
            record["covered"] = covering > 0
            record["lines"]["ceil"] = min(3, covering) / 3  # several records may cover it
            for level in ("file", "lines"):
                record[level]["all3"] = record[level].pop("all8")
        records.append(record)
    return records


def run_repo(job: dict) -> list[dict]:
    """Warm each engine's caches, then ask every question of every suite."""
    for engine in job["engines"]:
        history = HELDOUT.warm_up(str(engine.binary), job["repo"], engine.env, 6)
        if not history[-1]:
            print(f"{job['name']} {engine.label}: symbol index did not settle", flush=True)
        if job["documents"] and "doc-tracked" in job["suites"]:
            search.warm_index(engine, job["repo"])
    records = []
    for suite in job["suites"]:
        questions = job["code"] if suite.startswith("code") else job["documents"]
        for number, question in enumerate(questions):
            records += run_question(job, suite, number, question)
        print(f"{job['name']}: {suite} done ({len(questions)} questions)", flush=True)
    return records
