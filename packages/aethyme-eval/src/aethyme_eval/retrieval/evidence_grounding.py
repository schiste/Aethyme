"""Offline evaluation of independently judged statements against revision-pinned evidence.

Freeze: {"independently_judged": true, "tasks": [{"id": "...",
"kind": "current|historical|negative", "revision": "<git sha>",
"complete": true, "answers": [["<claim sha256>"]],
"judgments": {"<claim sha256>": {"verdict": "supported|unsupported|unknown",
"support_sets": [[["<git sha>", "path", 1, 2]]]}}}]}.

A claim digest hashes the exact UTF-8 claim text, as supplied by the independent
reviewer. Each support set is an alternative sufficient conjunction of spans.
An empty answer list represents a negative task only when review is complete.
Incomplete review never yields a successful grounded answer or abstention.

Results: {"freeze_sha256": "<sha256 of freeze bytes>", "results": {"<task id>":
{"revision": "<git sha>", "abstain": false, "claims": [{"text": "...",
"citations": [["<git sha>", "path", 1, 2]]}]}}}.

The freeze must originate from a trusted independent review process. This
scorer binds it to the result artifact and does not infer entailment from
citation overlap, infer reviewer independence, or inspect a working tree.
"""

import argparse
import hashlib
import json
import re
from collections import Counter
from pathlib import Path, PurePosixPath

from . import ratio

REVISION = re.compile(r"(?:[a-f0-9]{40}|[a-f0-9]{64})")
DIGEST = re.compile(r"[a-f0-9]{64}")
KINDS = ("current", "historical", "negative")
COUNTS = (
    "tasks",
    "grounded",
    "correct_abstention",
    "failed",
    "unknown",
    "missing_required_answer",
    "claims",
    "supported_claims",
    "unsupported_claims",
    "unknown_claims",
    "citations",
    "relevant_citations",
    "irrelevant_citations",
    "stale_citations",
    "unknown_citations",
)


def span_key(span):
    revision, path, start, end = span
    if (
        not REVISION.fullmatch(revision)
        or not path
        or PurePosixPath(path).is_absolute()
        or ".." in PurePosixPath(path).parts
        or PurePosixPath(path).as_posix() != path
        or type(start) is not int
        or type(end) is not int
        or not 1 <= start <= end
    ):
        raise ValueError("invalid span")
    return revision, path, start, end


def score_task(task, result):
    revision = task["revision"]
    complete = task["complete"]
    if (
        task["kind"] not in KINDS
        or not REVISION.fullmatch(revision)
        or result["revision"] != revision
        or type(complete) is not bool
        or type(result["abstain"]) is not bool
    ):
        raise ValueError("invalid task or result revision")
    judgments = {}
    for digest, judgment in task["judgments"].items():
        verdict = judgment["verdict"]
        if not DIGEST.fullmatch(digest) or verdict not in ("supported", "unsupported", "unknown"):
            raise ValueError("invalid claim judgment")
        sets = [frozenset(span_key(s) for s in spans) for spans in judgment["support_sets"]]
        if (
            (verdict == "supported") != bool(sets)
            or any(not spans for spans in sets)
            or any(span[0] != revision for spans in sets for span in spans)
        ):
            raise ValueError("invalid support sets")
        judgments[digest] = (verdict, sets)
    answers = [set(answer) for answer in task["answers"]]
    if any(not a or any(judgments.get(c, (None,))[0] != "supported" for c in a) for a in answers):
        raise ValueError("invalid reference answer")
    if (
        task["kind"] == "negative"
        and answers
        or complete
        and task["kind"] != "negative"
        and not answers
    ):
        raise ValueError("invalid answer kind")

    counts = Counter(tasks=1)
    emitted = set()
    for claim in result["claims"]:
        claim_text = claim["text"]
        if not claim_text.strip():
            raise ValueError("empty claim")
        digest = hashlib.sha256(claim_text.encode()).hexdigest()
        if digest in emitted:
            raise ValueError("duplicate claim")
        emitted.add(digest)
        verdict, sets = judgments.get(digest, ("unknown", []))
        citations = {span_key(span) for span in claim["citations"]}
        relevant = set().union(*sets)
        counts["claims"] += 1
        counts["citations"] += len(citations)
        for span in citations:
            if span[0] != revision:
                counts["stale_citations"] += 1
            elif verdict == "unknown":
                counts["unknown_citations"] += 1
            elif span in relevant:
                counts["relevant_citations"] += 1
            else:
                counts["irrelevant_citations"] += 1
        if verdict == "unknown":
            counts["unknown_claims"] += 1
        elif any(spans <= citations for spans in sets):
            counts["supported_claims"] += 1
        else:
            counts["unsupported_claims"] += 1

    missing = bool(answers) and not any(a <= emitted for a in answers)
    counts["missing_required_answer"] = int(complete and missing)
    abstain = result["abstain"]
    negative = task["kind"] == "negative"
    if (
        counts["unsupported_claims"]
        or counts["stale_citations"]
        or counts["irrelevant_citations"]
        or counts["missing_required_answer"]
        or abstain
        and emitted
        or complete
        and negative
        and not abstain
    ):
        counts["failed"] = 1
    elif not complete or counts["unknown_claims"]:
        counts["unknown"] = 1
    elif negative and abstain:
        counts["correct_abstention"] = 1
    elif not abstain and emitted:
        counts["grounded"] = 1
    else:
        counts["failed"] = 1
    return counts


def evaluate(frozen, run):
    freeze = json.loads(frozen)
    if (
        freeze["independently_judged"] is not True
        or hashlib.sha256(frozen).hexdigest() != run["freeze_sha256"]
    ):
        raise ValueError("unverified or mismatched freeze")
    tasks = freeze["tasks"]
    ids = {task["id"] for task in tasks}
    if not ids or len(ids) != len(tasks) or ids != run["results"].keys():
        raise ValueError("incomplete or duplicate tasks")
    groups = {kind: Counter() for kind in ("all", *KINDS)}
    for task in tasks:
        scores = score_task(task, run["results"][task["id"]])
        groups["all"].update(scores)
        groups[task["kind"]].update(scores)
    reports = {}
    for kind, counts in groups.items():
        known = counts["tasks"] - counts["unknown"]
        reports[kind] = {key: counts[key] for key in COUNTS} | {
            "judged_task_coverage": ratio(known, counts["tasks"]),
            "success_rate": ratio(counts["grounded"] + counts["correct_abstention"], known),
            "claim_support_rate": ratio(
                counts["supported_claims"], counts["claims"] - counts["unknown_claims"]
            ),
            "citation_relevance_rate": ratio(
                counts["relevant_citations"], counts["citations"] - counts["unknown_citations"]
            ),
        }
    return reports


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("freeze", type=Path)
    parser.add_argument("results", type=Path)
    args = parser.parse_args()
    try:
        report = evaluate(args.freeze.read_bytes(), json.loads(args.results.read_bytes()))
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        parser.exit(2, "invalid or incomplete evidence grounding inputs\n")
    print(json.dumps(report, sort_keys=True, indent=2))


if __name__ == "__main__":
    main()
