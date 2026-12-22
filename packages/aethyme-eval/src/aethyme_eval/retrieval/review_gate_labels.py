"""Resolve blind judgments using independent reviewers and explicit adjudication."""


def normalize(judgment, revision):
    if judgment is None:
        return None
    if (
        judgment["answerability"] not in {"positive", "negative"}
        or judgment["revision"] != revision
        or not isinstance(judgment["expected_outcome"], str)
        or not judgment["expected_outcome"].strip()
    ):
        raise ValueError("invalid judgment")
    grades = judgment["grades"]
    required = judgment["sufficient_sets"]
    forbidden = judgment["forbidden"]
    stale = judgment["stale"]
    if (
        not isinstance(grades, dict)
        or any(type(value) is not int or not 0 <= value <= 3 for value in grades.values())
        or not isinstance(required, list)
        or any(not isinstance(span_set, list) or not span_set for span_set in required)
        or not isinstance(forbidden, list)
        or not isinstance(stale, list)
        or bool(required) != (judgment["answerability"] == "positive")
    ):
        raise ValueError("invalid evidence judgment")
    blocked = set(forbidden) | set(stale)
    for span_set in required:
        if any(grades.get(span, 0) <= 0 or span in blocked for span in span_set):
            raise ValueError("required evidence is ungraded or forbidden")
    return {
        "answerability": judgment["answerability"],
        "revision": revision,
        "expected_outcome": judgment["expected_outcome"],
        "grades": grades,
        "sufficient_sets": sorted({tuple(sorted(set(spans))) for spans in required}),
        "forbidden": sorted(set(forbidden)),
        "stale": sorted(set(stale)),
    }


def resolve_labels(labels, cases, revision):
    resolved = {}
    agreements = {}
    reviewers = set()
    for label in labels:
        case_id = label["id"]
        if case_id not in cases or case_id in resolved:
            raise ValueError("unknown or duplicate label")
        reviews = label["reviews"]
        if len(reviews) != 2:
            raise ValueError("exactly two independent reviews required")
        people = {cases[case_id]["author"]}
        judgments = []
        for review in reviews:
            reviewer = review["reviewer"]
            if not reviewer or reviewer in people or review["blinded"] is not True:
                raise ValueError("reviewer independence not established")
            people.add(reviewer)
            reviewers.add(reviewer)
            judgments.append(normalize(review["judgment"], revision))
        agreed = judgments[0] == judgments[1] and judgments[0] is not None
        agreements[case_id] = agreed
        if agreed:
            if label.get("adjudication") is not None:
                raise ValueError("adjudication supplied for an agreed label")
            resolved[case_id] = judgments[0]
            continue
        adjudication = label.get("adjudication")
        if adjudication is None:
            resolved[case_id] = None
            continue
        reviewer = adjudication["reviewer"]
        if not reviewer or reviewer in people or adjudication["blinded"] is not True:
            raise ValueError("adjudicator independence not established")
        reviewers.add(reviewer)
        resolved[case_id] = normalize(adjudication["judgment"], revision)
    return resolved, agreements, reviewers
