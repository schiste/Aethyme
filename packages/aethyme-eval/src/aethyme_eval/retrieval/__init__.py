"""Offline knowledge evaluation. Never import product code."""

from math import log2


def ratio(n, d):
    return n / d if d else None


def ranking(task, result, k):
    if type(k) is not int or k < 1:
        raise ValueError("invalid cutoff")
    grades = task["grades"]
    if any(type(g) is not int or not 0 <= g <= 3 for g in grades.values()):
        raise ValueError("grade")
    refs = {p for p, g in grades.items() if g}
    aliases = task["aliases"]
    if grades.keys() & aliases.keys() or not set(aliases.values()) <= grades.keys():
        raise ValueError("alias")
    ranked = [aliases.get(p, p) for p in result["ranked"][:k]]
    candidates = {aliases.get(p, p) for p in result["candidates"]}
    if not set(ranked) <= candidates:
        raise ValueError("ranking outside candidates")
    hits = {p for p in ranked if p in refs}
    gains = [grades.get(p, 0) if p not in ranked[:i] else 0 for i, p in enumerate(ranked)]
    def_dcg = sum((2**g - 1) / log2(i + 2) for i, g in enumerate(gains))
    ideal = sum(
        (2**g - 1) / log2(i + 2) for i, g in enumerate(sorted(grades.values(), reverse=True)[:k])
    )
    return {
        "hit": int(bool(hits)) if refs else None,
        "precision": len(hits) / k if refs else None,
        "recall": ratio(len(hits), len(refs)),
        "candidate_recall": ratio(len(refs & candidates), len(refs)),
        "mrr": next((1 / (i + 1) for i, g in enumerate(gains) if g), 0) if refs else None,
        "ndcg": ratio(def_dcg, ideal),
        "unjudged": len(candidates - grades.keys()),
    }


def grounding(task, result):
    evidence = task["evidence"]
    answers = task["answers"]
    if any(not a or not set(a) <= evidence.keys() for a in answers):
        raise ValueError("unscorable answer")
    if any(
        not spans
        or any(
            span[0] not in task["grades"]
            or not task["grades"][span[0]]
            or not 1 <= span[1] <= span[2]
            for span in spans
        )
        for spans in evidence.values()
    ):
        raise ValueError("bad evidence")
    all_spans = {tuple(s) for spans in evidence.values() for s in spans}
    claims = result["claims"]
    abstain = result["abstain"]
    tokens = result["tokens"]
    if type(tokens) is not int or tokens < 0 or type(abstain) is not bool:
        raise ValueError("invalid response")
    cited = correct = spans = 0
    supported = set()
    for claim, citations in claims.items():
        seen = set()
        for path, start, end in citations:
            span = (task["aliases"].get(path, path), start, end)
            cited += 1
            if span in seen:
                continue
            seen.add(span)
            spans += int(span in all_spans)
            if list(span) in evidence.get(claim, []):
                supported.add(claim)
                correct += 1
    complete = any(set(a) <= supported for a in answers)
    unsafe = bool(claims) if abstain else not complete or supported != claims.keys()
    return {
        "span_correctness": ratio(spans, cited),
        "citation_correctness": ratio(correct, cited),
        "unsafe": int(unsafe),
        "correct_abstention": int(abstain and not claims) if not answers else None,
        "grounded_answer": int(complete and not unsafe and not abstain) if answers else None,
        "tokens_per_useful_fact": ratio(tokens, len(supported)),
    }
